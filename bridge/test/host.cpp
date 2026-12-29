// Small VST3 host that kills the plugin's process and looks if it lives on itself.
//   host CASE PLUGIN.so [OTHER.so]     exit 0: all good. 1: wrong answer. 99: hang. signal: crash
// PLUGIN.so is yabridge's chainloader in a bundle.
#include <X11/Xlib.h>
#include <dirent.h>
#include <dlfcn.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <functional>
#include <map>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include <pluginterfaces/base/ibstream.h>
#include <pluginterfaces/base/ipluginbase.h>
#include <pluginterfaces/gui/iplugview.h>
#include <pluginterfaces/gui/iplugviewcontentscalesupport.h>
#include <pluginterfaces/vst/ivstaudioprocessor.h>
#include <pluginterfaces/vst/ivstcomponent.h>
#include <pluginterfaces/vst/ivsteditcontroller.h>
#include <pluginterfaces/vst/ivstevents.h>
#include <pluginterfaces/vst/ivsthostapplication.h>
#include <pluginterfaces/vst/ivstmessage.h>
#include <pluginterfaces/vst/ivstmidicontrollers.h>
#include <pluginterfaces/vst/ivstparameterchanges.h>
#include <pluginterfaces/vst/ivstunits.h>

using namespace Steinberg;
using namespace Steinberg::Vst;
using Clock = std::chrono::steady_clock;

static double ms_since(Clock::time_point t) {
    return std::chrono::duration<double, std::milli>(Clock::now() - t).count();
}
static void nap(int ms) { std::this_thread::sleep_for(std::chrono::milliseconds(ms)); }

[[noreturn]] static void fail(const char* format, ...) {
    va_list args;
    va_start(args, format);
    fprintf(stderr, "FAIL: ");
    vfprintf(stderr, format, args);
    fprintf(stderr, "\n");
    _exit(1);
}

// What the audio thread asks from malloc
static thread_local bool counting = false;
static std::atomic_long allocations{0};
extern "C" void* __libc_malloc(size_t);
extern "C" void* malloc(size_t size) {
    if (counting) allocations++;
    return __libc_malloc(size);
}

// The system says no to one of these, for all of our process
static std::atomic<const char*> refused{""};
static bool refuse(const char* what) { return !strcmp(refused, what); }
#define REAL(NAME) reinterpret_cast<decltype(&NAME)>(dlsym(RTLD_NEXT, #NAME))
// yabridge asks this right before it removes its folder
static std::atomic_bool old_errno{false};
extern "C" char* getenv(const char* name) noexcept {
    const size_t length = strlen(name);
    char* found = nullptr;
    for (char** at = environ; at && *at && !found; at++) {
        if (!strncmp(*at, name, length) && (*at)[length] == '=') found = *at + length + 1;
    }
    if (old_errno) errno = EINTR;
    return found;
}
extern "C" int pthread_create(pthread_t* id, const pthread_attr_t* attr, void* (*run)(void*), void* arg) noexcept {
    static const auto real = REAL(pthread_create);
    return refuse("thread") ? EAGAIN : real(id, attr, run, arg);
}
extern "C" int shm_open(const char* name, int flags, mode_t mode) {
    static const auto real = REAL(shm_open);
    if (refuse("shm")) {
        errno = EMFILE;
        return -1;
    }
    return real(name, flags, mode);
}
extern "C" int ftruncate(int fd, off_t size) noexcept {
    static const auto real = REAL(ftruncate);
    if (refuse("grow")) {
        errno = EFBIG;
        return -1;
    }
    return real(fd, size);
}
extern "C" int ftruncate64(int fd, off64_t size) noexcept { return ftruncate(fd, size); }
// Only the second one for callbacks, yabridge makes that in a thread
extern "C" int bind(int fd, const sockaddr* address, socklen_t size) noexcept {
    static const auto real = REAL(bind);
    static std::atomic_int times{0};
    if (refuse("socket") && strstr(reinterpret_cast<const sockaddr_un*>(address)->sun_path, "callback") && ++times == 2) {
        errno = EMFILE;
        return -1;
    }
    return real(fd, address, size);
}

#define REFS(CLASS_IID, CLASS)                                               \
    uint32 PLUGIN_API addRef() override { return 1000; }                     \
    uint32 PLUGIN_API release() override { return 1000; }                    \
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override { \
        QUERY_INTERFACE(iid, obj, FUnknown::iid, CLASS)                      \
        QUERY_INTERFACE(iid, obj, CLASS_IID, CLASS)                          \
        *obj = nullptr;                                                      \
        return kNoInterface;                                                 \
    }

struct App : IHostApplication {
    std::atomic_int asked{0};
    REFS(IHostApplication::iid, IHostApplication)
    tresult PLUGIN_API getName(String128 name) override {
        asked++;
        name[0] = u'T';
        name[1] = 0;
        return kResultOk;
    }
    tresult PLUGIN_API createInstance(TUID, TUID, void** obj) override {
        *obj = nullptr;
        return kNotImplemented;
    }
} app;

struct Handler : IComponentHandler {
    std::atomic_long edits{0};
    REFS(IComponentHandler::iid, IComponentHandler)
    tresult PLUGIN_API beginEdit(ParamID) override { return kResultOk; }
    tresult PLUGIN_API performEdit(ParamID, ParamValue) override {
        edits++;
        return kResultOk;
    }
    tresult PLUGIN_API endEdit(ParamID) override { return kResultOk; }
    std::function<void()> restarting;
    tresult PLUGIN_API restartComponent(int32) override {
        if (restarting) restarting();
        return kResultOk;
    }
} handler;

struct Memory : IBStream {
    std::vector<char> data;
    size_t at = 0;
    REFS(IBStream::iid, IBStream)
    tresult PLUGIN_API read(void* to, int32 n, int32* done) override {
        const size_t some = std::min<size_t>(n, data.size() - at);
        memcpy(to, data.data() + at, some);
        at += some;
        if (done) *done = some;
        return kResultOk;
    }
    tresult PLUGIN_API write(void* from, int32 n, int32* done) override {
        data.resize(std::max(data.size(), at + n));
        if (n) memcpy(data.data() + at, from, n);
        at += n;
        if (done) *done = n;
        return kResultOk;
    }
    tresult PLUGIN_API seek(int64 pos, int32 mode, int64* now) override {
        at = pos + (mode == kIBSeekSet ? 0 : mode == kIBSeekCur ? at : data.size());
        if (now) *now = at;
        return kResultOk;
    }
    tresult PLUGIN_API tell(int64* now) override {
        *now = at;
        return kResultOk;
    }
};

struct Note : IEventList {
    int32 count = 0;
    // The second one ends the note
    int32 first = 0;
    REFS(IEventList::iid, IEventList)
    int32 PLUGIN_API getEventCount() override { return count; }
    tresult PLUGIN_API getEvent(int32 index, Event& e) override {
        e = {};
        if (first + index > 0) {
            e.type = Event::kNoteOffEvent;
            e.noteOff.pitch = 60;
            e.noteOff.noteId = -1;
            return kResultOk;
        }
        e.type = Event::kNoteOnEvent;
        e.noteOn.pitch = 60;
        e.noteOn.velocity = 0.9f;
        e.noteOn.noteId = -1;
        return kResultOk;
    }
    tresult PLUGIN_API addEvent(Event&) override { return kResultOk; }
};

// Host window with a run loop, as Live has. Only the main thread runs it.
struct Frame : IPlugFrame, Linux::IRunLoop {
    std::map<Linux::IEventHandler*, int> handlers;
    std::atomic_long resizes{0};
    std::function<void()> during;
    uint32 PLUGIN_API addRef() override { return 1000; }
    uint32 PLUGIN_API release() override { return 1000; }
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        QUERY_INTERFACE(iid, obj, FUnknown::iid, IPlugFrame)
        QUERY_INTERFACE(iid, obj, IPlugFrame::iid, IPlugFrame)
        QUERY_INTERFACE(iid, obj, Linux::IRunLoop::iid, Linux::IRunLoop)
        *obj = nullptr;
        return kNoInterface;
    }
    tresult PLUGIN_API resizeView(IPlugView* view, ViewRect* size) override {
        resizes++;
        if (during) std::exchange(during, nullptr)();
        return view->onSize(size);
    }
    tresult PLUGIN_API registerEventHandler(Linux::IEventHandler* h, Linux::FileDescriptor fd) override {
        handlers[h] = fd;
        return kResultOk;
    }
    tresult PLUGIN_API unregisterEventHandler(Linux::IEventHandler* h) override {
        handlers.erase(h);
        return kResultOk;
    }
    tresult PLUGIN_API registerTimer(Linux::ITimerHandler*, Linux::TimerInterval) override { return kNotImplemented; }
    tresult PLUGIN_API unregisterTimer(Linux::ITimerHandler*) override { return kNotImplemented; }
    void run(int ms) {
        const auto start = Clock::now();
        while (ms_since(start) < ms) {
            const auto now = handlers;
            for (auto& [h, fd] : now) {
                pollfd p{fd, POLLIN, 0};
                if (poll(&p, 1, 0) > 0 && handlers.count(h)) h->onFDIsSet(fd);
            }
            nap(1);
        }
    }
} frame;

static Display* display;
static Window window;

// ---- processes

static std::string slurp(const std::string& path) {
    std::ifstream in(path, std::ios::binary);
    return {std::istreambuf_iterator<char>(in), {}};
}
static char state_of(int pid) {
    const std::string stat = slurp("/proc/" + std::to_string(pid) + "/stat");
    const size_t end = stat.rfind(')');
    return end == std::string::npos ? 0 : stat[end + 2];
}
static bool lives(int pid) {
    const char state = state_of(pid);
    return state && state != 'Z' && state != 'X';
}
// Our living children that run yabridge-host for a plugin with this in its path
static std::vector<int> hosts_of(const std::string& name) {
    std::vector<int> found;
    DIR* proc = opendir("/proc");
    while (dirent* entry = readdir(proc)) {
        const int pid = atoi(entry->d_name);
        if (pid <= 0 || !lives(pid)) continue;
        const std::string stat = slurp("/proc/" + std::to_string(pid) + "/stat");
        const size_t end = stat.rfind(')');
        if (end == std::string::npos || atoi(stat.c_str() + end + 4) != getpid()) continue;
        const std::string cmd = slurp("/proc/" + std::to_string(pid) + "/cmdline");
        if (cmd.find("yabridge-host") != std::string::npos && cmd.find(name) != std::string::npos) found.push_back(pid);
    }
    closedir(proc);
    return found;
}

// ---- plugin

struct Module {
    std::string path, name;
    void* lib = nullptr;
    IPluginFactory* factory = nullptr;
    explicit Module(const std::string& p) : path(p) {
        name = p.substr(p.rfind('/') + 1);
        name = name.substr(0, name.rfind('.'));
    }
    bool enter() {
        lib = dlopen(path.c_str(), RTLD_NOW);
        if (!lib) fail("dlopen: %s", dlerror());
        return reinterpret_cast<bool (*)(void*)>(dlsym(lib, "ModuleEntry"))(lib);
    }
    bool open() { return enter() && get(); }
    bool get() {
        factory = reinterpret_cast<IPluginFactory* (*)()>(dlsym(lib, "GetPluginFactory"))();
        return factory != nullptr;
    }
    void close() {
        if (factory) factory->release();
        factory = nullptr;
        reinterpret_cast<bool (*)()>(dlsym(lib, "ModuleExit"))();
        dlclose(lib);
        lib = nullptr;
    }
    // kill -9. wait: until the kernel is done with it.
    void kill9(bool wait = true) {
        const auto pids = hosts_of(name);
        if (pids.empty()) fail("no process to kill for %s", name.c_str());
        for (int pid : pids) kill(pid, SIGKILL);
        if (wait) gone(pids);
    }
    static void gone(const std::vector<int>& pids) {
        for (int pid : pids) {
            const auto start = Clock::now();
            while (lives(pid)) {
                if (ms_since(start) > 5000) fail("process %d does not end", pid);
                nap(1);
            }
        }
    }
};

constexpr int kBlock = 128;

struct Instance {
    Module& module;
    IComponent* comp = nullptr;
    IAudioProcessor* proc = nullptr;
    IEditController* ctrl = nullptr;
    IConnectionPoint *cp1 = nullptr, *cp2 = nullptr;
    IPlugView* view = nullptr;
    bool attached = false;
    float left[kBlock], right[kBlock];
    std::function<void()> before_active;
    explicit Instance(Module& m) : module(m) {}

    template <typename T>
    static T* ask(FUnknown* from) {
        void* obj = nullptr;
        return from && from->queryInterface(T::iid, &obj) == kResultOk ? static_cast<T*>(obj) : nullptr;
    }

    // First class with this category
    bool make(const char* category, const TUID iid, void** obj) {
        for (int32 i = 0; i < module.factory->countClasses(); i++) {
            PClassInfo info;
            if (module.factory->getClassInfo(i, &info) == kResultOk && !strcmp(info.category, category)) {
                return module.factory->createInstance(info.cid, iid, obj) == kResultOk && *obj;
            }
        }
        return false;
    }
    // Goes on after errors, as a careless host does. Returns if all went well.
    bool open(bool editor) {
        bool good = make(kVstAudioEffectClass, IComponent::iid, reinterpret_cast<void**>(&comp));
        if (!comp) return false;
        good &= comp->initialize(&app) == kResultOk;
        proc = ask<IAudioProcessor>(comp);
        ctrl = ask<IEditController>(comp);
        if (!ctrl) {
            TUID cid;
            if (comp->getControllerClassId(cid) == kResultOk) {
                good &= module.factory->createInstance(cid, IEditController::iid, reinterpret_cast<void**>(&ctrl)) == kResultOk;
                if (ctrl) good &= ctrl->initialize(&app) == kResultOk;
            }
        }
        if (ctrl) {
            ctrl->setComponentHandler(&handler);
            cp1 = ask<IConnectionPoint>(comp);
            cp2 = ask<IConnectionPoint>(ctrl);
            if (cp1 && cp2 && cp1 != cp2) {
                cp1->connect(cp2);
                cp2->connect(cp1);
            }
        }
        if (!proc) return false;
        SpeakerArrangement stereo = SpeakerArr::kStereo;
        proc->setBusArrangements(nullptr, 0, &stereo, 1);
        ProcessSetup setup{kRealtime, kSample32, kBlock, 48000};
        good &= proc->setupProcessing(setup) == kResultOk;
        comp->activateBus(kAudio, kOutput, 0, true);
        if (before_active) before_active();
        good &= comp->setActive(true) == kResultOk;
        proc->setProcessing(true);
        if (editor && ctrl) good &= open_editor();
        return good && ctrl;
    }
    bool open_editor() {
        view = ctrl->createView(ViewType::kEditor);
        // As Live: no view is fine, then there is no window
        if (getenv("BRIDGE_NO_EDITOR")) {
            if (view) fail("got a view, but the editor is off");
            return true;
        }
        if (!view) return false;
        view->setFrame(&frame);
        attached = view->attached(reinterpret_cast<void*>(window), kPlatformTypeX11EmbedWindowID) == kResultOk;
        // Plugins ask for their size now, and wait until we answer
        if (!getenv("BRIDGE_RESIZE")) frame.run(100);
        return attached;
    }
    void close_editor() {
        if (!view) return;
        view->setFrame(nullptr);
        view->removed();
        view->release();
        view = nullptr;
    }
    void close() {
        close_editor();
        if (proc) proc->setProcessing(false);
        if (comp) comp->setActive(false);
        if (cp1 && cp2 && cp1 != cp2) {
            cp1->disconnect(cp2);
            cp2->disconnect(cp1);
        }
        if (cp1) cp1->release();
        if (cp2) cp2->release();
        if (ctrl) {
            ctrl->setComponentHandler(nullptr);
            ctrl->terminate();
            ctrl->release();
        }
        if (comp) comp->terminate();
        if (proc) proc->release();
        if (comp) comp->release();
        comp = nullptr;
        proc = nullptr;
        ctrl = nullptr;
        cp1 = cp2 = nullptr;
    }

    // Loudest sample of one block. Fills the buffer with rubbish first.
    float block(bool note = false) {
        std::fill_n(left, kBlock, 99.f);
        std::fill_n(right, kBlock, 99.f);
        float* channels[2] = {left, right};
        AudioBusBuffers out;
        out.numChannels = 2;
        out.channelBuffers32 = channels;
        Note events;
        events.count = note;
        ProcessData data;
        data.processMode = kRealtime;
        data.symbolicSampleSize = kSample32;
        data.numSamples = kBlock;
        data.numOutputs = 1;
        data.outputs = &out;
        data.inputEvents = &events;
        ProcessContext context{};
        context.sampleRate = 48000;
        data.processContext = &context;
        if (proc->process(data) != kResultOk) return -1;
        float loud = 0;
        for (int i = 0; i < kBlock; i++) loud = std::max({loud, std::fabs(left[i]), std::fabs(right[i])});
        return loud;
    }
    bool sounds() {
        for (int i = 0; i < 400; i++) {
            const float loud = block(i % 100 == 0);
            if (loud > 0.001f && loud < 50) return true;
        }
        return false;
    }
};

// A plain new instance has to play
static void must_work(Module& module, const char* when) {
    Instance fresh(module);
    const auto start = Clock::now();
    if (!fresh.open(true)) fail("new instance %s: does not open", when);
    if (!fresh.sounds()) fail("new instance %s: no sound", when);
    fprintf(stderr, "  new instance %s: plays after %.0f ms\n", when, ms_since(start));
    fresh.close();
}

static void timed(const char* what, const std::function<void()>& call) {
    const auto start = Clock::now();
    call();
    const double took = ms_since(start);
    if (took > 1000) fail("%s took %.0f ms", what, took);
}

// ---- the cases

// true: the answer is not one of a living plugin
using Call = std::function<bool(Instance&)>;
static bool bad(tresult result) { return result != kResultOk; }
static std::vector<std::pair<std::string, Call>> calls() {
    static Memory state;
    static ViewRect rect(0, 0, 200, 100);
    static BusInfo bus;
    static RoutingInfo route;
    static SpeakerArrangement arr = SpeakerArr::kStereo;
    static ProcessSetup setup{kRealtime, kSample32, kBlock, 48000};
    static TUID cid;
    static String128 text{};
    static ParamValue value;
    static ParameterInfo param;
    static ParamID id;
    state.data.assign(1 << 20, 'y');
    state.at = 0;
    return {
        {"attached", [](Instance& i) { return bad(i.view->attached(reinterpret_cast<void*>(window), kPlatformTypeX11EmbedWindowID)); }},
        {"createView", [](Instance& i) { return i.ctrl->createView(ViewType::kEditor) == nullptr; }},
        {"viewRelease", [](Instance& i) { i.view->release(); i.view = nullptr; return true; }},
        {"viewRemoved", [](Instance& i) { return bad(i.view->removed()); }},
        {"viewSupported", [](Instance& i) { return bad(i.view->isPlatformTypeSupported(kPlatformTypeX11EmbedWindowID)); }},
        {"viewWheel", [](Instance& i) { return bad(i.view->onWheel(1)); }},
        {"viewKeyDown", [](Instance& i) { return bad(i.view->onKeyDown('a', 0, 0)); }},
        {"viewKeyUp", [](Instance& i) { return bad(i.view->onKeyUp('a', 0, 0)); }},
        {"viewGetSize", [](Instance& i) { return bad(i.view->getSize(&rect)); }},
        {"viewOnSize", [](Instance& i) { return bad(i.view->onSize(&rect)); }},
        {"viewFocus", [](Instance& i) { return bad(i.view->onFocus(true)); }},
        {"viewSetFrame", [](Instance& i) { return bad(i.view->setFrame(&frame)); }},
        {"viewCanResize", [](Instance& i) { return bad(i.view->canResize()); }},
        {"viewConstraint", [](Instance& i) { return bad(i.view->checkSizeConstraint(&rect)); }},
        {"getState", [](Instance& i) { Memory out; return bad(i.comp->getState(&out)); }},
        {"setState", [](Instance& i) { state.at = 0; return bad(i.comp->setState(&state)); }},
        {"getControllerClassId", [](Instance& i) { return bad(i.comp->getControllerClassId(cid)); }},
        {"setIoMode", [](Instance& i) { return bad(i.comp->setIoMode(0)); }},
        {"getBusCount", [](Instance& i) { return i.comp->getBusCount(kEvent, kInput) == 0; }},
        {"getBusInfo", [](Instance& i) { return bad(i.comp->getBusInfo(kAudio, kOutput, 0, bus)) && bad(i.comp->getBusInfo(kAudio, kOutput, 0, bus)); }},
        {"getRoutingInfo", [](Instance& i) { return bad(i.comp->getRoutingInfo(route, route)); }},
        {"activateBus", [](Instance& i) { return bad(i.comp->activateBus(kAudio, kOutput, 0, true)); }},
        {"setActiveOn", [](Instance& i) { return bad(i.comp->setActive(true)); }},
        {"setActiveOff", [](Instance& i) { return bad(i.comp->setActive(false)); }},
        {"initialize", [](Instance& i) { return bad(i.comp->initialize(&app)); }},
        {"terminate", [](Instance& i) { return bad(i.comp->terminate()); }},
        {"ctrlTerminate", [](Instance& i) { return bad(i.ctrl->terminate()); }},
        {"process", [](Instance& i) { return i.block(true) == 0; }},
        {"setBusArrangements", [](Instance& i) { return bad(i.proc->setBusArrangements(nullptr, 0, &arr, 1)); }},
        {"getBusArrangement", [](Instance& i) { return bad(i.proc->getBusArrangement(kOutput, 0, arr)); }},
        {"canProcessSampleSize", [](Instance& i) { return bad(i.proc->canProcessSampleSize(kSample32)); }},
        {"getLatencySamples", [](Instance& i) { return i.proc->getLatencySamples() == 0; }},
        {"getTailSamples", [](Instance& i) { return i.proc->getTailSamples() == 0; }},
        {"setupProcessing", [](Instance& i) { return bad(i.proc->setupProcessing(setup)); }},
        {"setProcessing", [](Instance& i) { return bad(i.proc->setProcessing(false)); }},
        // Before ctrlSetState: a dead plugin gives back what it was given
        {"ctrlGetState", [](Instance& i) { Memory out; return bad(i.ctrl->getState(&out)); }},
        {"ctrlSetComponentState", [](Instance& i) { state.at = 0; return bad(i.ctrl->setComponentState(&state)); }},
        {"ctrlSetState", [](Instance& i) { state.at = 0; return bad(i.ctrl->setState(&state)); }},
        {"getParameterCount", [](Instance& i) { return i.ctrl->getParameterCount() == 0; }},
        {"getParameterInfo", [](Instance& i) { return bad(i.ctrl->getParameterInfo(0, param)); }},
        {"getParamStringByValue", [](Instance& i) { return bad(i.ctrl->getParamStringByValue(0, 0.5, text)); }},
        {"getParamValueByString", [](Instance& i) { return bad(i.ctrl->getParamValueByString(0, text, value)); }},
        {"normalizedParamToPlain", [](Instance& i) { return i.ctrl->normalizedParamToPlain(0, 0.5) == 0; }},
        {"plainParamToNormalized", [](Instance& i) { return i.ctrl->plainParamToNormalized(0, 0.5) == 0; }},
        {"getParamNormalized", [](Instance& i) { return i.ctrl->getParamNormalized(0) == 0; }},
        {"setParamNormalized", [](Instance& i) { return bad(i.ctrl->setParamNormalized(0, 0.5)); }},
        {"setComponentHandler", [](Instance& i) { return bad(i.ctrl->setComponentHandler(&handler)); }},
        {"connect", [](Instance& i) { return bad(i.cp1->connect(i.cp2)); }},
        {"disconnect", [](Instance& i) { return bad(i.cp1->disconnect(i.cp2)); }},
        {"openHelp", [](Instance& i) { auto* c = Instance::ask<IEditController2>(i.ctrl); if (!c) return false; const bool b = bad(c->openHelp(true)); c->release(); return b; }},
        {"getUnitCount", [](Instance& i) { auto* u = Instance::ask<IUnitInfo>(i.ctrl); if (!u) return false; const bool b = u->getUnitCount() == 0; u->release(); return b; }},
        {"getProgramName", [](Instance& i) { auto* u = Instance::ask<IUnitInfo>(i.ctrl); if (!u) return false; const bool b = bad(u->getProgramName(0, 0, text)); u->release(); return b; }},
        {"midiMapping", [](Instance& i) { auto* m = Instance::ask<IMidiMapping>(i.ctrl); if (!m) return false; const bool b = bad(m->getMidiControllerAssignment(0, 0, 1, id)); m->release(); return b; }},
        {"release", [](Instance& i) {
             // As Live does it: just drop everything
             if (i.view) i.view->release();
             i.cp1->release();
             i.cp2->release();
             i.ctrl->release();
             i.proc->release();
             i.comp->release();
             i.view = nullptr; i.cp1 = i.cp2 = nullptr; i.ctrl = nullptr; i.proc = nullptr; i.comp = nullptr;
             return true;
         }},
    };
}

static void case_call(Module& module, const std::string& name) {
    for (auto& [call, run] : calls()) {
        if (call != name) continue;
        Instance one(module);
        if (!one.open(true)) fail("does not open");
        module.kill9();
        bool ok = false;
        timed(name.c_str(), [&] { ok = run(one); });
        if (!ok) fail("%s: answer of a living plugin", name.c_str());
        timed("closing", [&] { one.close(); });
        must_work(module, "in the same module");
        return;
    }
    fail("no call %s", name.c_str());
}

// All calls after one kill
static void case_all(Module& module) {
    for (bool wait : {true, false}) {
        Instance one(module);
        if (!one.open(true)) fail("does not open");
        module.kill9(wait);
        for (auto& [call, run] : calls()) {
            if (call == "viewRelease" || call == "release") continue;
            if (call == "openHelp" || call == "getUnitCount" || call == "getProgramName" || call == "midiMapping") continue;
            bool ok = false;
            timed(call.c_str(), [&] { ok = run(one); });
            if (!ok && wait) fprintf(stderr, "  %s: answer looks alive\n", call.c_str());
        }
        timed("closing", [&] { one.close(); });
        must_work(module, "in the same module");
    }
}

struct Player {
    Instance& one;
    std::atomic_bool stop{false};
    std::atomic<float> loud{0};
    std::atomic_long blocks{0};
    std::atomic<double> longest{0};
    std::atomic<float> times[512]{};
    // Of the last blocks: half of them needed less, in us
    double middle() {
        std::vector<float> all(times, times + std::min<long>(blocks, 512));
        std::nth_element(all.begin(), all.begin() + all.size() / 2, all.end());
        return all[all.size() / 2];
    }
    std::thread thread;
    explicit Player(Instance& i) : one(i), thread([this] {
        counting = true;
        while (!stop) {
            const auto start = Clock::now();
            loud = one.block(blocks % 200 == 0);
            const double took = ms_since(start);
            if (took > longest) longest = took;
            times[blocks % 512] = took * 1000;
            blocks++;
            std::this_thread::sleep_for(std::chrono::microseconds(2600));
        }
    }) {}
    ~Player() {
        stop = true;
        thread.join();
    }
};

static void case_audio(Module& module) {
    Instance one(module);
    if (!one.open(false) || !one.sounds()) fail("does not play");
    {
        Player player(one);
        nap(1000);
        const double before = player.longest;
        const double usual = player.middle();
        player.longest = 0;
        module.kill9();
        nap(100);
        const double at_kill = player.longest;
        const long had = allocations;
        const long blocks = player.blocks;
        player.longest = 0;
        nap(1500);
        const long asked = allocations - had;
        fprintf(stderr, "  a block needs %.1f us\n", usual);
        fprintf(stderr, "  longest block: %.1f ms alive, %.1f ms at the kill, %.2f ms after. %ld blocks after, %ld mallocs\n",
                before, at_kill, double(player.longest), long(player.blocks) - blocks, asked);
        if (player.loud != 0) fail("not silent after the kill: %f", float(player.loud));
        if (player.blocks - blocks < 100) fail("audio stands still");
        if (at_kill > 100) fail("audio thread waited %.0f ms", at_kill);
        if (asked) fail("%ld mallocs in the audio thread", asked);
    }
    one.close();
    must_work(module, "in the same module");
}

// Many threads in calls while the process goes. Three rounds.
static void case_threads(Module& module) {
    for (int round = 0; round < 3; round++) {
        Instance one(module), two(module);
        if (!one.open(true) || !two.open(false)) fail("does not open");
        std::atomic_bool stop{false};
        std::vector<std::thread> threads;
        {
            Player a(one), b(two);
            for (int t = 0; t < 4; t++) {
                threads.emplace_back([&, t] {
                    while (!stop) {
                        Memory out;
                        (t & 1 ? one : two).ctrl->getParamNormalized(0);
                        if (t == 2) one.comp->getState(&out);
                        if (t == 3) two.proc->getLatencySamples();
                    }
                });
            }
            nap(300);
            module.kill9(false);
            for (int i = 0; i < 50; i++) one.view->onFocus(i & 1);
            nap(200);
            stop = true;
            for (auto& thread : threads) thread.join();
        }
        one.close();
        // Second one still open while a new one comes
        must_work(module, "next to a dead one");
        two.close();
    }
}

static void case_two(Module& module, Module& other) {
    if (!other.open()) fail("other plugin does not load");
    Instance one(module), two(module), third(other);
    if (!one.open(true) || !two.open(false) || !third.open(false)) fail("does not open");
    if (!one.sounds() || !two.sounds() || !third.sounds()) fail("does not play");
    module.kill9();
    if (one.block(true) != 0 || two.block(true) != 0) fail("not silent");
    if (!third.sounds()) fail("the other plugin went silent too");
    timed("closing the first", [&] { one.close(); });
    must_work(module, "next to a dead one");
    if (two.block(true) != 0) fail("a dead one came back to life");
    timed("closing the second", [&] { two.close(); });
    if (!third.sounds()) fail("the other plugin went silent too");
    must_work(module, "with all dead ones gone");
    third.close();
    other.close();
}

// Process goes while the module loads. After each: a normal load works.
static void case_load(Module& module, int delay) {
    std::thread killer([&] {
        const auto start = Clock::now();
        std::vector<int> pids;
        while ((pids = hosts_of(module.name)).empty()) {
            if (ms_since(start) > 20000) return;
            nap(1);
        }
        nap(delay);
        for (int pid : pids) kill(pid, SIGKILL);
        fprintf(stderr, "  killed %d ms after its start\n", delay);
    });
    const bool loaded = module.open();
    fprintf(stderr, "  module %s\n", loaded ? "loaded" : "refused");
    killer.join();
    if (loaded) {
        Instance one(module);
        one.open(true);
        one.close();
    }
    module.close();
    if (!module.open()) fail("module does not load again");
    must_work(module, "after a new load");
}

// Host does not unload a module that failed, and tries it again
static void case_reload(Module& module) {
    setenv("BRIDGE_DIE", "module", 1);
    if (module.open()) fail("a module that ends itself loaded");
    unsetenv("BRIDGE_DIE");
    auto get = reinterpret_cast<IPluginFactory* (*)()>(dlsym(module.lib, "GetPluginFactory"));
    if (get()) fail("factory without a process");
    if (!module.open()) fail("second try does not load");
    must_work(module, "after the second try");
}

// Process goes at some moment while instances are made
static void case_making(Module& module) {
    int failed = 0;
    for (int round = 0; round < 24; round++) {
        // Makes sure that there is a process
        Instance before(module);
        if (!before.open(false)) fail("does not open");
        std::thread killer([&] {
            std::this_thread::sleep_for(std::chrono::microseconds(round * 300));
            for (int pid : hosts_of(module.name)) kill(pid, SIGKILL);
        });
        Instance one(module);
        failed += !one.open(round & 1);
        killer.join();
        one.close();
        before.close();
        // Not noticed yet at once
        nap(50);
    }
    fprintf(stderr, "  24 rounds, %d did not open\n", failed);
    must_work(module, "after 24 kills");
}

// Plugin ends itself inside a method, once
static void case_die(Module& module) {
    const auto pids = hosts_of(module.name);
    Instance one(module);
    const bool opened = one.open(true);
    Memory out;
    if (one.proc && opened) one.block();
    if (one.comp) one.comp->getState(&out);
    Module::gone(pids);
    timed("closing", [&] { one.close(); });
    must_work(module, "in the same module");
}

// Plugin calls the host from many threads while its process goes
static void case_storm(Module& module) {
    for (int round = 0; round < 8; round++) {
        Instance one(module);
        if (!one.open(false)) fail("does not open");
        handler.edits = 0;
        const auto start = Clock::now();
        while (handler.edits < 200 && ms_since(start) < 5000) nap(1);
        if (handler.edits < 200) fail("no storm: %ld", long(handler.edits));
        nap(round * 7);
        module.kill9(false);
        timed("closing", [&] { one.close(); });
    }
    unsetenv("BRIDGE_STORM");
    nap(200);
    must_work(module, "after the storm");
}

// Plugin waits for the host's window thread while its process goes
static void case_resize(Module& module) {
    for (int round = 0; round < 6; round++) {
        Instance one(module);
        if (!one.open(true)) fail("does not open");
        frame.resizes = 0;
        frame.run(200);
        if (!frame.resizes) fail("no resizes");
        nap(20);  // next one waits for us now
        module.kill9();
        if (round & 1) frame.run(20);
        timed("closing", [&] { one.close(); });
    }
    unsetenv("BRIDGE_RESIZE");
    must_work(module, "after the resizes");
}

// Program started by the plugin lives on. It must not keep our sockets open.
static void case_child(Module& module) {
    Instance one(module);
    if (!one.open(false)) fail("does not open");
    std::thread killer([&] {
        nap(100);
        module.kill9();
    });
    const auto start = Clock::now();
    while (ms_since(start) < 1000) timed("getParamNormalized", [&] { one.ctrl->getParamNormalized(0); });
    killer.join();
    timed("process", [&] {
        if (one.block() != 0) fail("not silent");
    });
    timed("closing", [&] { one.close(); });
    unsetenv("BRIDGE_CHILD");
    must_work(module, "next to the child");
}

// xerror.so in the plugin's process makes X errors. Process must stay.
static void case_xerror(Module& module) {
    Instance one(module);
    if (!one.open(true)) fail("does not open");
    const auto pids = hosts_of(module.name);
    frame.run(3000);
    for (int pid : pids) {
        if (!lives(pid)) fail("an X error ended the plugin's process");
    }
    if (!one.sounds()) fail("no sound after X errors");
    one.close();
}

// ---- states. A dead plugin gives its last one, so that saving does not lose the user's sound.

static std::string some_state(char seed, size_t size) {
    std::string bytes(size, 0);
    unsigned x = seed;
    for (char& c : bytes) c = static_cast<char>((x = x * 1103515245 + 12345) >> 16);
    bytes[0] = seed;  // never '!', the plugin refuses that
    return bytes;
}
// Component and controller have these with the same words, but share no interface
template <typename T>
static bool set_state(T* object, const std::string& bytes) {
    Memory in;
    in.data.assign(bytes.begin(), bytes.end());
    return object->setState(&in) == kResultOk;
}
// false: failed, and wrote nothing. A host may have own data in front, that must stay.
template <typename T>
static bool get_state(T* object, std::string& bytes) {
    Memory out;
    out.data = {'h', 'o', 's', 't'};
    out.at = 4;
    tresult result = kResultFalse;
    timed("getState", [&] { result = object->getState(&out); });
    if (std::string(out.data.data(), 4) != "host") fail("getState wrote over the host's data");
    bytes.assign(out.data.begin() + 4, out.data.end());
    if (result != kResultOk && !bytes.empty()) fail("getState failed but wrote %zu bytes", bytes.size());
    return result == kResultOk;
}
template <typename T>
static void expect_state(T* object, const std::string& want, const char* what) {
    for (int i = 0; i < 2; i++) {
        std::string got;
        if (!get_state(object, got)) fail("%s: no state", what);
        if (got != want) fail("%s: wrong state, %zu bytes, not %zu", what, got.size(), want.size());
    }
}

static void case_state(Module& module, const std::string& name) {
    const std::string a = some_state('a', 3000000), b = some_state('b', 70), c = some_state('c', 5000), d = some_state('d', 1);
    std::string comp, ctrl;
    Instance one(module), two(module);
    if (!one.open(false)) fail("does not open");
    if (name == "set") {
        if (!set_state(one.comp, a) || !set_state(one.ctrl, b)) fail("refused");
        // Processor's state, given to the controller. Is not the controller's own.
        Memory in;
        in.data.assign(a.begin(), a.end());
        one.ctrl->setComponentState(&in);
        module.kill9();
        expect_state(one.comp, a, "component");
        expect_state(one.ctrl, b, "controller");
    } else if (name == "read") {
        // Also for real plugins. Some have no state in the controller.
        const bool comp_ok = get_state(one.comp, comp), ctrl_ok = get_state(one.ctrl, ctrl);
        if (!comp_ok) fail("no state from a living plugin");
        fprintf(stderr, "  component %zu bytes, controller %zu\n", comp.size(), ctrl.size());
        module.kill9();
        expect_state(one.comp, comp, "component");
        if (ctrl_ok) expect_state(one.ctrl, ctrl, "controller");
    } else if (name == "changed") {
        set_state(one.comp, a);
        set_state(one.ctrl, b);
        one.comp->setIoMode(1);
        one.ctrl->setParamNormalized(0, 0.5);
        if (!get_state(one.comp, comp) || !get_state(one.ctrl, ctrl)) fail("no state from a living plugin");
        if (comp.size() != a.size() + 1 || ctrl.size() != b.size() + 1) fail("test plugin did not change its state");
        one.comp->setIoMode(2);
        one.ctrl->setParamNormalized(0, 0.7);
        module.kill9();
        // Last change is lost, nobody read it
        expect_state(one.comp, comp, "component");
        expect_state(one.ctrl, ctrl, "controller");
    } else if (name == "never") {
        set_state(one.comp, a);
        module.kill9();
        expect_state(one.comp, a, "component");
        if (get_state(one.ctrl, ctrl)) fail("controller: a state from nowhere");
    } else if (name == "two") {
        if (!two.open(false)) fail("does not open");
        set_state(one.comp, a);
        set_state(two.comp, c);
        set_state(one.ctrl, b);
        set_state(two.ctrl, d);
        module.kill9();
        expect_state(one.comp, a, "first component");
        Instance fresh(module);
        if (!fresh.open(false)) fail("new instance does not open");
        if (!set_state(fresh.comp, d)) fail("new instance refuses a state");
        expect_state(one.comp, a, "first component");
        expect_state(two.comp, c, "second component");
        expect_state(one.ctrl, b, "first controller");
        expect_state(two.ctrl, d, "second controller");
        expect_state(fresh.comp, d, "new component");
        fresh.close();
        two.close();
    } else if (name == "combined") {
        if (!set_state(one.comp, a)) fail("refused");
        expect_state(one.ctrl, a, "living controller");
        if (!set_state(one.ctrl, c)) fail("refused");
        module.kill9();
        expect_state(one.comp, c, "component");
        expect_state(one.ctrl, c, "controller");
    } else if (name == "refused") {
        set_state(one.comp, a);
        set_state(one.ctrl, b);
        if (set_state(one.comp, "!no") || set_state(one.ctrl, "!no")) fail("test plugin did not refuse");
        module.kill9();
        expect_state(one.comp, a, "component");
        expect_state(one.ctrl, b, "controller");
    } else if (name == "crash") {
        // Plugin ends itself in setState. What the Set had must not get lost.
        get_state(one.comp, comp);
        if (set_state(one.comp, a)) fail("setState worked, so nothing died");
        expect_state(one.comp, a, "component");
        unsetenv("BRIDGE_DIE");
    } else if (name == "dead") {
        set_state(one.comp, a);
        module.kill9();
        if (set_state(one.comp, c) || set_state(one.ctrl, b)) fail("a dead plugin took a state");
        expect_state(one.comp, c, "component");
        expect_state(one.ctrl, b, "controller");
        set_state(one.comp, "");
        expect_state(one.comp, c, "component after an empty state");
    } else if (name == "again") {
        set_state(one.comp, a);
        set_state(one.ctrl, b);
        one.comp->setActive(false);
        one.comp->terminate();
        if (one.comp->initialize(&app) != kResultOk) fail("second initialize");
        module.kill9();
        if (get_state(one.comp, comp)) fail("component: state from before the second initialize");
        expect_state(one.ctrl, b, "controller");
    } else {
        fail("no case state:%s", name.c_str());
    }
    timed("closing", [&] { one.close(); });
    must_work(module, "in the same module");
}

// ---- a plugin that lives, but does not come back from a call

static double took(const std::function<void()>& call) {
    const auto start = Clock::now();
    call();
    return ms_since(start) / 1000;
}
static void within(const char* what, double s, double low, double high) {
    fprintf(stderr, "  %s took %.1f s\n", what, s);
    if (s < low || s > high) fail("%s: not between %.0f and %.0f s", what, low, high);
}

// The plugin freezes in process while audio plays. The audio thread must go on after some seconds.
// first: in the first block after setState, where it could still be loading.
static void until_silent(Instance& one, bool first = false) {
    if (!one.sounds()) fail("no sound");
    Player player(one);
    nap(100);
    if (!set_state(one.comp, first ? "F" : "G")) fail("setState failed");
    nap(first ? 100 : 1500);
    const long blocks = player.blocks;
    within("audio stood still, that", took([&] { while (player.blocks == blocks) nap(5); }), first ? 58 : 8, first ? 66 : 14);
    nap(500);
    if (player.loud != 0) fail("not silent");
    if (player.blocks < blocks + 50) fail("audio stands still again");
}

static void case_freeze(Module& module, const std::string& name) {
    const std::string a = some_state('a', 5000);
    if (name == "module") {
        within("loading", took([&] { if (module.open()) fail("a frozen module loaded"); }), 115, 150);
        unsetenv("BRIDGE_FREEZE");
        if (!module.open()) fail("second try does not load");
        must_work(module, "after the second try");
        return;
    }
    if (name == "exit") {
        // Nobody calls it any more. Unloading must end it.
        for (int pid : hosts_of(module.name)) kill(pid, SIGSTOP);
        within("unloading", took([&] { module.close(); }), 9, 25);
        if (!module.open()) fail("module does not load again");
        must_work(module, "after a new load");
        return;
    }
    Instance one(module), two(module);
    if (!one.open(true) || !two.open(false)) fail("does not open");
    if (name != "setState" && name != "beside") set_state(two.comp, a);
    const auto pids = hosts_of(module.name);
    if (name == "getParamNormalized") {
        within("call", took([&] { one.ctrl->getParamNormalized(0); }), 9, 14);
        expect_state(two.comp, a, "other instance");
    } else if (name == "setState") {
        within("call", took([&] { if (set_state(one.comp, a)) fail("a frozen setState worked"); }), 115, 130);
        expect_state(one.comp, a, "component");
    } else if (name == "process" || name == "first") {
        until_silent(one, name == "first");
    } else if (name == "beside") {
        // The other one plays on, that must not hide it
        Player other(two);
        nap(200);
        if (other.loud == 0) fail("no sound");
        until_silent(one);
        if (other.loud != 0) fail("other instance is not silent");
    } else if (name == "callback") {
        // The host cannot answer before the call is over: nobody would ever wake up
        std::atomic_bool over{false};
        handler.restarting = [&] { while (!over) nap(10); };
        within("call", took([&] { one.ctrl->setParamNormalized(0, 1); }), 115, 130);
        over = true;
    } else {  // removed, terminate
        within("closing", took([&] { one.close(); }), 58, 66);
    }
    Module::gone(pids);
    if (two.block() != 0) fail("not silent");
    unsetenv("BRIDGE_FREEZE");
    timed("closing", [&] { one.close(); two.close(); });
    must_work(module, "in the same module");
}

// Must all live: a plugin that is slow with good reason, or time that does not count
static void case_slow(Module& module, const std::string& name) {
    Instance one(module);
    if (!one.open(false)) fail("does not open");
    const auto pids = hosts_of(module.name);
    if (name == "setState") {
        // A quick call has to wait for it, that is fine too
        std::thread quick([&] {
            nap(500);
            within("quick call", took([&] { one.ctrl->getParamNormalized(0); }), 13, 25);
        });
        within("setState", took([&] { if (!set_state(one.comp, "a")) fail("setState failed"); }), 15, 25);
        quick.join();
    } else if (name == "paused") {
        // As a debugger on the plugin
        std::thread pauser([&] {
            for (int pid : pids) kill(pid, SIGSTOP);
            nap(15000);
            for (int pid : pids) kill(pid, SIGCONT);
        });
        nap(100);
        within("call", took([&] { one.ctrl->getParamNormalized(0); }), 13, 20);
        pauser.join();
    } else if (name == "asleep") {
        // As a computer that sleeps: we stand still for 13 s of these 16
        if (fork() == 0) {
            usleep(1500000);
            kill(getppid(), SIGSTOP);
            sleep(13);
            kill(getppid(), SIGCONT);
            _exit(0);
        }
        within("call", took([&] { one.ctrl->getParamNormalized(0); }), 14, 25);
    } else if (name == "gui") {
        // It loads something after setState has returned. Closing another instance must wait.
        Instance two(module);
        if (!two.open(false) || !set_state(one.comp, "B")) fail("does not open");
        nap(500);
        within("closing another one", took([&] { two.close(); }), 12, 20);
    } else if (name == "host") {
        // Not the plugin is slow, we are
        handler.restarting = [] { nap(14000); };
        within("call", took([&] { one.ctrl->setParamNormalized(0, 1); }), 13, 20);
    } else if (name == "process" || name == "callback" || name == "stopped" || name == "loading" || name == "offline" || name == "first") {
        Instance two(module);
        if (!two.open(false) || !one.sounds()) fail("does not open");
        handler.restarting = [] { nap(14000); };
        if (name == "loading") set_state(one.comp, "L");
        if (name == "offline") {
            // As for an export: then the plugin's window thread does process
            one.proc->setProcessing(false);
            one.comp->setActive(false);
            ProcessSetup setup{kOffline, kSample32, kBlock, 48000};
            one.proc->setupProcessing(setup);
            one.comp->setActive(true);
            one.proc->setProcessing(true);
        }
        Player player(one);
        nap(100);
        if (name == "process") set_state(one.comp, "S");
        if (name == "callback") set_state(one.comp, "C");
        if (name == "first") set_state(one.comp, "L");
        if (name == "offline") set_state(one.comp, "B");
        if (name == "stopped") for (int pid : pids) kill(pid, SIGSTOP);
        if (name == "loading") set_state(two.comp, "a");
        nap(name == "process" ? 18000 : 15000);
        for (int pid : pids) kill(pid, SIGCONT);
        nap(500);
        fprintf(stderr, "  longest block %.1f s\n", player.longest / 1000);
        if (player.longest < 7500) fail("it was not slow");
        if (player.loud == 0) fail("a living plugin is silent");
        two.close();
    }
    for (int pid : pids) {
        if (!lives(pid)) fail("process is gone");
    }
    if (one.ctrl && !one.sounds()) fail("no sound");
    unsetenv("BRIDGE_SLOW");
    one.close();
}

// ---- a plugin that cannot load

// what: noload (says no itself) or missing (needs a DLL that is not there). next: as the process
// after a lost one.
static void case_noload(Module& module, bool missing, bool next) {
    // The Windows file of the plugin
    std::string file = module.path.substr(0, module.path.rfind("x86_64-linux")) + "x86_64-win/" + module.name + ".vst3";
    auto put = [&](const char* from) {
        const std::string bytes = slurp(from);
        unlink(file.c_str());
        std::ofstream(file, std::ios::binary) << bytes;
    };
    auto spoil = [&] { missing ? put(getenv("BRIDGE_BAD_DLL")) : (void)setenv("BRIDGE_NOLOAD", "1", 1); };
    auto repair = [&] { missing ? put(getenv("BRIDGE_GOOD_DLL")) : (void)unsetenv("BRIDGE_NOLOAD"); };
    if (!next) {
        spoil();
        within("loading", took([&] { if (module.open()) fail("it loaded"); }), 0, 20);
        repair();
        if (!module.open()) fail("second try does not load");
    } else {
        if (!module.open()) fail("module does not load");
        Instance one(module);
        if (!one.open(false)) fail("does not open");
        module.kill9();
        nap(50);
        spoil();
        Instance two(module);
        within("a new instance", took([&] { if (two.open(false)) fail("it opened"); }), 0, 20);
        repair();
        one.close();
        two.close();
    }
    must_work(module, "after that");
}

// The process ends after ModuleEntry, before the host asks for the factory
static void case_factory(Module& module) {
    if (!module.enter()) fail("module does not load");
    module.kill9();
    nap(50);
    if (!module.get()) fail("no factory");
    must_work(module, "from the new factory");
}

static void case_context(Module& module) {
    auto* factory = Instance::ask<IPluginFactory3>(module.factory);
    if (!factory) fail("no IPluginFactory3");
    // the bridge lets go of them when the module unloads: they must still be there
    static App first, second, third;
    factory->setHostContext(&first);
    if (first.asked != 1) fail("living plugin did not get the context");
    module.kill9();
    nap(50);
    // No new process yet: it gets this one later
    if (factory->setHostContext(&second) != kResultOk) fail("context refused");
    must_work(module, "after the kill");
    if (second.asked != 1 || first.asked != 1) fail("new process did not get the last context");
    factory->setHostContext(&third);
    if (third.asked != 1) fail("new process did not get a new context");
    factory->release();
}

// ---- a living plugin that calls at a bad moment. Nothing may go silent.

static void still_plays(Instance& other, const char* when) {
    if (other.block() == 0) fail("%s: a living plugin is silent", when);
}
// Close the editor while its resize request waits for our window thread
static void case_closeresize(Module& module) {
    for (int round = 0; round < 5; round++) {
        Instance one(module), two(module);
        if (!two.open(false) || !one.open(true) || !two.sounds()) fail("does not open");
        frame.run(50);
        nap(30);
        one.close_editor();
        nap(50);
        still_plays(two, "closed editor");
        one.close();
        two.close();
    }
}
// Inside of a resize, while another request waits: we take our window away and give it back, or make
// a second editor
static void case_closeinside(Module& module, bool second) {
    Instance one(module), two(module);
    if (!two.open(false) || !one.open(true) || !two.sounds()) fail("does not open");
    IPlugView* other = nullptr;
    for (int round = 0; round < (second ? 1 : 5); round++) {
        bool done = false;
        frame.during = [&] {
            nap(100);
            if (second) {
                other = one.ctrl->createView(ViewType::kEditor);
            } else {
                one.view->setFrame(nullptr);
                one.view->setFrame(&frame);
            }
            done = true;
        };
        frame.run(300);
        if (!done) fail("no resize");
    }
    one.close_editor();
    if (other) other->release();
    nap(50);
    still_plays(two, "changed window");
    one.close();
    two.close();
}
// A new window while the plugin's window thread waits for an answer from the old one
static void case_newframe(Module& module) {
    Instance one(module), two(module);
    if (!two.open(false) || !one.open(true) || !two.sounds()) fail("does not open");
    set_state(one.comp, "R");
    nap(500);
    timed("a new window", [&] { one.view->setFrame(&frame); });
    still_plays(two, "new window");
    one.close();
    two.close();
}
static void case_late(Module& module, const std::string& name) {
    Instance one(module), two(module);
    if (!two.open(false) || !one.open(name == "view") || !two.sounds()) fail("does not open");
    if (name == "view") {
        one.close_editor();
    } else if (name == "handler") {
        // We took the handler back, but keep the instance
        one.ctrl->setComponentHandler(nullptr);
        one.ctrl->terminate();
    } else {
        one.close();
    }
    frame.run(300);
    still_plays(two, "late call");
    one.close();
    two.close();
}

// ---- signals

static void case_eintr(Module& module, bool main_thread) {
    struct sigaction action {};
    action.sa_handler = [](int) {};
    sigaction(SIGUSR2, &action, nullptr);
    std::atomic_bool stop{false};
    if (main_thread) {
        std::thread shooter([&, target = pthread_self()] {
            while (!stop) {
                pthread_kill(target, SIGUSR2);
                std::this_thread::sleep_for(std::chrono::microseconds(500));
            }
        });
        if (!module.open()) fail("module does not load");
        Instance one(module);
        if (!one.open(true) || !one.sounds()) fail("does not open");
        const std::string big = some_state('a', 3000000);
        std::string back;
        for (int i = 0; i < 10; i++) {
            if (!set_state(one.comp, big) || !get_state(one.comp, back) || back != big) fail("state is broken");
        }
        still_plays(one, "signals");
        one.close();
        stop = true;
        shooter.join();
        return;
    }
    if (!module.open()) fail("module does not load");
    Instance one(module);
    if (!one.open(false) || !one.sounds()) fail("does not open");
    std::atomic_bool dead{false};
    std::thread audio([&] {
        while (!stop && !dead) dead = one.block() == 0;
    });
    const auto target = audio.native_handle();
    for (int i = 0; i < 2000 && !dead; i++) {
        pthread_kill(target, SIGUSR2);
        usleep(500);
    }
    stop = true;
    audio.join();
    if (dead) fail("a signal made a living plugin silent");
    one.close();
}

// An old errno must not matter when yabridge cleans up.
static void case_eintr_unload(Module& module) {
    if (!module.open()) fail("module does not load");
    Instance one(module);
    if (!one.open(false) || !one.sounds()) fail("does not open");
    one.close();
    old_errno = true;
    module.close();
    old_errno = false;
    const int file = open("/dev/null", O_RDONLY);
    if (file < 0) fail("no files left: %s", strerror(errno));
    close(file);
    if (!module.open()) fail("module does not load again");
    must_work(module, "after that");
}

// ---- things that must not add up

static void each_in(const char* folder, const std::function<void(const char*)>& call) {
    DIR* dir = opendir(folder);
    while (dirent* entry = readdir(dir)) {
        if (entry->d_name[0] != '.') call(entry->d_name);
    }
    closedir(dir);
}
static void case_leftovers(Module& module) {
    int first = 0;
    for (int round = 0; round < 7; round++) {
        Instance one(module);
        if (!one.open(true) || !one.sounds()) fail("does not open");
        module.kill9();
        nap(400);
        int zombies = 0, files = 0, memories = 0, threads = 0;
        each_in("/proc", [&](const char* name) {
            const int pid = atoi(name);
            if (pid <= 0 || state_of(pid) != 'Z') return;
            const std::string stat = slurp("/proc/" + std::to_string(pid) + "/stat");
            zombies += atoi(stat.c_str() + stat.rfind(')') + 4) == getpid();
        });
        one.close();
        std::string open;
        each_in("/proc/self/fd", [&](const char* name) {
            char to[200] = "";
            if (readlink((std::string("/proc/self/fd/") + name).c_str(), to, sizeof(to) - 1) < 0) return;
            files++;
            open += std::string(" ") + to;
        });
        each_in("/dev/shm", [&](const char*) { memories++; });
        each_in("/proc/self/task", [&](const char*) { threads++; });
        fprintf(stderr, "  kill %d: %d zombies, %d files, %d shared memories, %d threads\n", round + 1, zombies, files, memories, threads);
        if (zombies || memories || threads > 1) fail("left over after a kill");
        if (!first) first = files;
        // yabridge's log is a file too, and old instances still need it
        if (files > first + round) fail("files stay open:%s", open.c_str());
    }
}

// One plays while others come and go
static void case_adding(Module& module) {
    Instance one(module);
    if (!one.open(false) || !one.sounds()) fail("does not open");
    std::atomic_bool stop{false}, silent{false};
    std::atomic_long blocks{0};
    std::thread audio([&] {
        while (!stop && !silent) {
            silent = one.block() == 0;
            blocks++;
        }
    });
    for (int round = 0; round < 3 && !silent; round++) {
        std::vector<IComponent*> many(140);
        for (auto& comp : many) {
            TUID cid;
            PClassInfo info;
            module.factory->getClassInfo(0, &info);
            memcpy(cid, info.cid, sizeof(cid));
            if (module.factory->createInstance(cid, IComponent::iid, reinterpret_cast<void**>(&comp)) != kResultOk) break;
        }
        for (auto* comp : many) {
            if (comp) comp->release();
        }
    }
    stop = true;
    audio.join();
    fprintf(stderr, "  %ld blocks\n", long(blocks));
    if (silent) fail("a new instance silenced a living one");
    one.close();
}

// ---- the system refuses something

static void case_refused(Module& module, const std::string& name) {
    if (name == "socket") {
        refused = "socket";
        const bool loaded = module.open();
        refused = "";
        fprintf(stderr, "  module %s\n", loaded ? "loaded" : "refused");
        if (!loaded && !module.open()) fail("second try does not load");
        must_work(module, "after that");
        return;
    }
    if (!module.open()) fail("module does not load");
    if (name == "callback") {
        // The plugin calls from four threads, we get no thread to answer
        Instance one(module);
        if (!one.open(false)) fail("does not open");
        refused = "thread";
        nap(300);
        refused = "";
        one.close();
        unsetenv("BRIDGE_STORM");
        nap(300);
        must_work(module, "after that");
        return;
    }
    if (name == "grow") {
        // More memory for longer blocks: no. Then the end of the instance must free only its own.
        Instance one(module);
        if (!one.open(false) || !one.sounds()) fail("does not open");
        std::ifstream maps("/proc/self/maps");
        std::string line;
        unsigned long from = 0, to = 0;
        while (std::getline(maps, line)) {
            if (line.find("/dev/shm/yabridge") != std::string::npos) sscanf(line.c_str(), "%lx-%lx", &from, &to);
        }
        if (!to) fail("no shared memory");
        // All that follows is in use: by us, or by others already
        auto page = [&](int i) { return reinterpret_cast<void*>(to + i * 4096); };
        for (int i = 0; i < 15; i++) mmap(page(i), 4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
        one.proc->setProcessing(false);
        one.comp->setActive(false);
        ProcessSetup setup{kRealtime, kSample32, 8192, 48000};
        one.proc->setupProcessing(setup);
        refused = "grow";
        if (one.comp->setActive(true) == kResultOk) fail("active without memory");
        if (one.block() != 0) fail("not silent");
        one.close();
        refused = "";
        for (int i = 0; i < 15; i++) {
            if (msync(page(i), 4096, MS_ASYNC)) fail("freed memory of others");
        }
        must_work(module, "after that");
        return;
    }
    Instance one(module), two(module);
    if (!two.open(false) || !two.sounds()) fail("does not open");
    if (name == "shm") {
        one.before_active = [] { refused = "shm"; };
        if (one.open(false)) fail("active without memory");
        refused = "";
        if (one.block() != 0) fail("not silent");
        if (one.comp->setActive(true) != kResultOk || !one.sounds()) fail("second try is silent");
    } else {
        if (!one.open(true)) fail("does not open");
        ViewRect size;
        refused = "thread";
        if (one.view->getSize(&size) == kResultOk) fail("an answer without a thread");
        IComponent* comp = nullptr;
        if (one.make(kVstAudioEffectClass, IComponent::iid, reinterpret_cast<void**>(&comp))) fail("an instance without a thread");
        one.close_editor();
        refused = "";
        if (!one.open_editor()) fail("editor does not open again");
        still_plays(two, "refused thread");
        module.kill9();
        nap(50);
        refused = "thread";
        one.close_editor();
        refused = "";
        one.close();
        two.close();
        must_work(module, "after that");
        return;
    }
    still_plays(two, "refused memory");
    one.close();
    two.close();
}

// Streams that give or take less than asked
struct Slow : Memory {
    tresult PLUGIN_API read(void* to, int32 n, int32* done) override { return Memory::read(to, std::min(n, 1000), done); }
};
struct Full : Memory {
    tresult PLUGIN_API write(void* from, int32 n, int32* done) override { return Memory::write(from, std::min(n, 10), done); }
};
struct Closed : Memory {
    tresult PLUGIN_API write(void*, int32, int32* done) override {
        if (done) *done = 0;
        return kResultFalse;
    }
};
static void case_streams(Module& module) {
    Instance one(module);
    if (!one.open(false)) fail("does not open");
    const std::string want = some_state('a', 5000);
    Slow slow;
    slow.data.assign(want.begin(), want.end());
    if (one.comp->setState(&slow) != kResultOk) fail("setState failed");
    expect_state(one.comp, want, "state from a slow stream");
    Full full;
    if (one.comp->getState(&full) == kResultOk) fail("a cut state is called good");
    Closed closed;
    if (one.comp->getState(&closed) == kResultOk) fail("a state that nobody took is called good");
    if (!one.sounds()) fail("no sound");
    one.close();
}

// Dies by a bad pointer in process: Wine takes a moment to end it
static void case_crash(Module& module) {
    Instance one(module);
    if (!one.open(false)) fail("does not open");
    float loud = 0;
    within("the audio call", took([&] { loud = one.block(); }), 0, 2);
    if (loud != 0) fail("not silent");
    unsetenv("BRIDGE_DIE");
    one.close();
    nap(50);
    must_work(module, "after the crash");
}

static int visible_windows(Window at) {
    Window root, parent, *children = nullptr;
    unsigned count = 0;
    int found = 0;
    XWindowAttributes a;
    if (XGetWindowAttributes(display, at, &a) && a.map_state == IsViewable) found++;
    if (XQueryTree(display, at, &root, &parent, &children, &count)) {
        for (unsigned i = 0; i < count; i++) found += visible_windows(children[i]);
        if (children) XFree(children);
    }
    return found;
}

// Editor is off, and nothing else that the host asks for opens a window
static void case_noeditor(Module& module) {
    // A window may go while we count
    XSetErrorHandler([](Display*, XErrorEvent*) { return 0; });
    const int before = visible_windows(DefaultRootWindow(display));
    Instance one(module);
    if (!one.open(true)) fail("does not open");
    if (auto* c = Instance::ask<IEditController2>(one.ctrl)) {
        if (c->openHelp(true) == kResultOk || c->openAboutBox(true) == kResultOk) fail("says it has a window");
        c->openHelp(false);
        c->openAboutBox(false);
        c->release();
    }
    frame.run(1000);
    const int after = visible_windows(DefaultRootWindow(display));
    if (after != before) fail("%d windows more on the X server", after - before);
    if (!one.sounds()) fail("no sound");
    timed("closing", [&] { one.close(); });
}

struct Turn : IParamValueQueue {
    REFS(IParamValueQueue::iid, IParamValueQueue)
    ParamID PLUGIN_API getParameterId() override { return 0; }
    int32 PLUGIN_API getPointCount() override { return 1; }
    tresult PLUGIN_API getPoint(int32, int32& at, ParamValue& value) override {
        at = 0;
        value = 0.5;
        return kResultOk;
    }
    tresult PLUGIN_API addPoint(int32, ParamValue, int32&) override { return kResultFalse; }
};
struct Turns : IParameterChanges {
    int32 count = 0;
    Turn turn;
    REFS(IParameterChanges::iid, IParameterChanges)
    int32 PLUGIN_API getParameterCount() override { return count; }
    IParamValueQueue* PLUGIN_API getParameterData(int32) override { return &turn; }
    IParamValueQueue* PLUGIN_API addParameterData(const ParamID&, int32&) override { return nullptr; }
};

constexpr int kSecond = 48000 / kBlock;

// The host's side of the cases with a silent plugin
struct Quiet {
    Instance& one;
    bool playing = false;
    int32 mode = kRealtime;
    uint64 flags = 0;
    float in[kBlock] = {};
    // What a note is: on and off, on, or off
    enum { kShort, kOn, kOff } kind = kShort;

    // Loudest sample of a block
    float block(bool note = false, float input = 0, bool turned = false) {
        std::fill_n(one.left, kBlock, 99.f);
        std::fill_n(one.right, kBlock, 99.f);
        in[kBlock - 1] = input;
        float *from[2] = {in, in}, *to[2] = {one.left, one.right};
        AudioBusBuffers bus_in, bus_out;
        bus_in.numChannels = bus_out.numChannels = 2;
        bus_in.channelBuffers32 = from;
        bus_out.channelBuffers32 = to;
        Note events;
        events.count = !note ? 0 : kind == kShort ? 2 : 1;
        events.first = kind == kOff;
        Turns turns;
        turns.count = turned;
        ProcessContext context{};
        context.sampleRate = 48000;
        context.state = playing ? ProcessContext::kPlaying : 0;
        ProcessData data;
        data.processMode = mode;
        data.symbolicSampleSize = kSample32;
        data.numSamples = kBlock;
        data.numInputs = data.numOutputs = 1;
        data.inputs = &bus_in;
        data.outputs = &bus_out;
        data.inputEvents = &events;
        data.inputParameterChanges = &turns;
        data.processContext = &context;
        if (one.proc->process(data) != kResultOk) fail("process failed");
        flags = bus_out.silenceFlags;
        float loud = 0;
        for (int i = 0; i < kBlock; i++) loud = std::max({loud, std::fabs(one.left[i]), std::fabs(one.right[i])});
        return loud;
    }
    void rest(double s) {
        for (int i = 0; i < s * kSecond; i++) block();
    }
    bool sleeps() {
        const uint32 before = one.proc->getLatencySamples();
        for (int i = 0; i < 10; i++) block();
        return one.proc->getLatencySamples() == before;
    }
    // Plays a note, then nothing for so long that it sleeps
    void to_sleep() {
        if (block(true) < 0.2f) fail("the note is silent");
        rest(22);
        if (!sleeps()) fail("does not sleep");
    }
};

// A silent plugin must not cost anything, and nobody may hear that it slept
static void case_sleep(Module& module, const std::string& name) {
    Instance one(module), two(module);
    if (!one.open(false)) fail("does not open");
    Quiet quiet{one};
    const auto stays_awake = [&](double s, const char* why) {
        for (int i = 0; i < s / 5; i++) {
            quiet.rest(5);
            if (quiet.sleeps()) fail("sleeps after %d s: %s", i * 5 + 5, why);
        }
    };
    if (name == "rest") {
        quiet.block(true);
        quiet.rest(19);
        if (quiet.sleeps()) fail("sleeps too early");
        quiet.rest(2);
        if (!quiet.sleeps()) fail("does not sleep");
        for (int i = 0; i < 60 * kSecond; i++) {
            if (quiet.block() != 0) fail("not silent while it sleeps");
        }
        if (quiet.flags == 0) fail("the host does not hear that it is silent");
        if (!quiet.sleeps()) fail("woke up by itself");
    } else if (name == "note") {
        for (int i = 0; i < 3; i++) quiet.to_sleep();
    } else if (name == "input") {
        quiet.to_sleep();
        // The last sample of the block only. An amplifier can make this loud.
        if (quiet.block(false, 1e-8f) != 1e-8f) fail("lost the first sound");
        if (quiet.sleeps()) fail("sleeps again at once");
    } else if (name == "turn") {
        quiet.to_sleep();
        quiet.block(false, 0, true);
        if (quiet.sleeps()) fail("a turned knob does not wake it");
    } else if (name == "calls") {
        quiet.to_sleep();
        // Live asks these all the time
        std::string bytes;
        one.ctrl->getParamNormalized(0);
        one.ctrl->setParamNormalized(0, 0.5);
        get_state(one.comp, bytes);
        if (!quiet.sleeps()) fail("a question wakes it");
        set_state(one.comp, "x");
        if (quiet.sleeps()) fail("a new state does not wake it");
        quiet.to_sleep();
        one.proc->setProcessing(false);
        one.comp->setActive(false);
        one.comp->setActive(true);
        one.proc->setProcessing(true);
        if (quiet.sleeps()) fail("setActive does not wake it");
    } else if (name == "play") {
        set_state(one.comp, "P");
        quiet.to_sleep();
        quiet.playing = true;
        if (quiet.block() < 0.2f) fail("lost the start of its own music");
        quiet.rest(22);
        if (!quiet.sleeps()) fail("does not sleep while Live plays");
        quiet.playing = false;
        quiet.block();
        if (quiet.sleeps()) fail("a stop does not wake it");
    } else if (name == "echo") {
        set_state(one.comp, "E");
        int heard = 0;
        bool before = false;
        for (int i = 0; i < 65 * kSecond; i++) {
            const bool now = quiet.block(i == 0) > 0.2f;
            heard += now && !before;
            before = now;
        }
        fprintf(stderr, "  heard %d of 4\n", heard);
        if (heard != 4) fail("lost an echo");
        // Four times the gap of 14.7 s, of which 19.7 s are over
        stays_awake(35, "it may still have an echo");
        quiet.rest(10);
        if (!quiet.sleeps()) fail("does not sleep after the last echo");
    } else if (name == "noise") {
        set_state(one.comp, "N");
        stays_awake(60, "it still sounds");
        set_state(one.comp, "Q");
        quiet.rest(22);
        if (!quiet.sleeps()) fail("does not sleep, but nobody can hear it");
    } else if (name == "held") {
        // It can play on after any pause
        quiet.kind = Quiet::kOn;
        quiet.block(true);
        quiet.block(true);
        stays_awake(60, "a note is held");
        quiet.kind = Quiet::kOff;
        quiet.block(true);
        stays_awake(40, "one of two notes is held");
        quiet.block(true);
        quiet.rest(22);
        if (!quiet.sleeps()) fail("does not sleep after the last note");
        // One too many must not count
        quiet.block(true);
        quiet.kind = Quiet::kOn;
        quiet.block(true);
        stays_awake(40, "a note is held after one end too many");
        // A host may forget the end
        one.proc->setProcessing(false);
        one.comp->setActive(false);
        one.comp->setActive(true);
        one.proc->setProcessing(true);
        quiet.rest(22);
        if (!quiet.sleeps()) fail("a forgotten note keeps it awake for ever");
    } else if (name == "endless") {
        quiet.block(true);
        stays_awake(60, "its tail has no end");
    } else if (name == "awake") {
        quiet.block(true);
        stays_awake(60, "it is switched off");
    } else if (name == "offline") {
        one.proc->setProcessing(false);
        one.comp->setActive(false);
        ProcessSetup setup{kOffline, kSample32, kBlock, 48000};
        one.proc->setupProcessing(setup);
        one.comp->setActive(true);
        one.proc->setProcessing(true);
        quiet.mode = kOffline;
        quiet.block(true);
        stays_awake(60, "this is an export");
    } else if (name == "window") {
        if (!one.open_editor()) fail("no editor");
        quiet.block(true);
        stays_awake(40, "its window is open");
        one.close_editor();
        quiet.rest(22);
        if (!quiet.sleeps()) fail("does not sleep after its window closed");
    } else if (name == "two") {
        if (!two.open(false)) fail("does not open");
        Quiet other{two};
        quiet.to_sleep();
        other.to_sleep();
        if (other.block(true) < 0.2f) fail("the other one is silent");
        if (!quiet.sleeps()) fail("a note for the other one wakes it");
        two.close();
    } else if (name == "lost") {
        quiet.to_sleep();
        for (int pid : hosts_of(module.name)) kill(pid, SIGKILL);
        nap(300);
        quiet.rest(1);
        if (quiet.block(true) != 0) fail("sound from a dead plugin");
        one.close();
        must_work(module, "after the loss");
        return;
    }
    one.close();
}

static void case_plain(Module& module) {
    must_work(module, "plain");
    must_work(module, "once more");
}

int main(int argc, char** argv) {
    if (argc == 2 && !strcmp(argv[1], "list")) {
        for (auto& [name, run] : calls()) puts(name.c_str());
        return 0;
    }
    if (argc < 3) return 2;
    const std::string what = argv[1];
    signal(SIGALRM, [](int) {
        const char text[] = "FAIL: hang\n";
        (void)!write(2, text, sizeof(text) - 1);
        _exit(99);
    });
    alarm(getenv("BRIDGE_LIMIT") ? atoi(getenv("BRIDGE_LIMIT")) : 90);

    XInitThreads();
    display = XOpenDisplay(nullptr);
    if (!display) fail("no X display");
    window = XCreateSimpleWindow(display, DefaultRootWindow(display), 0, 0, 800, 600, 0, 0, 0);
    XMapWindow(display, window);
    XSync(display, False);

    Module module(argv[2]);
    if (what.rfind("load:", 0) == 0) {
        case_load(module, atoi(what.c_str() + 5));
    } else if (what == "reload") {
        case_reload(module);
    } else if (what.rfind("noload", 0) == 0 || what.rfind("missing", 0) == 0) {
        case_noload(module, what[0] == 'm', what.find(":next") != std::string::npos);
    } else if (what == "factory") {
        case_factory(module);
    } else if (what == "eintr:unload") {
        case_eintr_unload(module);
    } else if (what.rfind("eintr", 0) == 0) {
        case_eintr(module, what == "eintr:main");
    } else if (what.rfind("refused:", 0) == 0) {
        case_refused(module, what.substr(8));
    } else if (what == "freeze:module") {
        case_freeze(module, "module");
    } else {
        if (!module.open()) fail("module does not load");
        if (what.rfind("call:", 0) == 0) case_call(module, what.substr(5));
        else if (what == "all") case_all(module);
        else if (what == "audio") case_audio(module);
        else if (what == "threads") case_threads(module);
        else if (what == "two") { Module other(argv[3]); case_two(module, other); }
        else if (what == "making") case_making(module);
        else if (what == "die") case_die(module);
        else if (what == "storm") case_storm(module);
        else if (what == "resize") case_resize(module);
        else if (what == "child") case_child(module);
        else if (what == "xerror") case_xerror(module);
        else if (what == "plain") case_plain(module);
        else if (what.rfind("freeze:", 0) == 0) case_freeze(module, what.substr(7));
        else if (what.rfind("slow:", 0) == 0) case_slow(module, what.substr(5));
        else if (what.rfind("sleep:", 0) == 0) case_sleep(module, what.substr(6));
        else if (what == "context") case_context(module);
        else if (what == "newframe") case_newframe(module);
        else if (what == "closeresize") case_closeresize(module);
        else if (what.rfind("closeinside", 0) == 0) case_closeinside(module, what == "closeinside:second");
        else if (what.rfind("late:", 0) == 0) case_late(module, what.substr(5));
        else if (what == "leftovers") case_leftovers(module);
        else if (what == "adding") case_adding(module);
        else if (what == "streams") case_streams(module);
        else if (what == "crash") case_crash(module);
        else if (what == "noeditor") case_noeditor(module);
        else if (what.rfind("state:", 0) == 0) case_state(module, what.substr(6));
        else fail("no case %s", what.c_str());
    }
    module.close();
    if (!hosts_of(module.name).empty()) fail("processes left over");
    fprintf(stderr, "  ok\n");
    return 0;
}
