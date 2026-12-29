// Tiny Windows VST3 plugin: plays 0.25 on both outputs. Dies or makes noise when told by environment:
//   BRIDGE_DIE=<method>  process ends itself inside that method, as a crashing plugin does
//   BRIDGE_FREEZE=<method>  never comes back from that method
//   BRIDGE_SLOW=<method>    needs 16 s for it
//   BRIDGE_STORM=1       four threads call the host without a pause while active
//   BRIDGE_RESIZE=<n>    asks for a new size from n threads, all the time, while the editor is open
//   BRIDGE_CHILD=1       starts a program that lives on after us
//   BRIDGE_CRASH=1       with BRIDGE_DIE: by a bad pointer, not by TerminateProcess
//   BRIDGE_NOLOAD=1      refuses to load
//   BRIDGE_LATE=1        calls the host a moment after it is told to stop: performEdit after
//                        terminate, resizeView after removed
//   BRIDGE_VBLANK=1      the editor opens only if the screen's refresh signal of DXGI comes, as in JUCE 9
//   BRIDGE_DIRECT2D=early  the editor opens only if it draws right with Direct2D, and new render targets are
//                        quick then. =late: it loads Direct2D only then
//   BRIDGE_COMBINED=1    one object is both component and controller
//   BRIDGE_RESTART=1     setParamNormalized calls the host's restartComponent and waits for it
// A component's state that starts with one of these letters changes only that instance:
//   B  busy for 14 s on the window thread, a moment after setState
//   F  process never comes back
//   G  the same, but only after 100 blocks
//   R  asks for a new size on the window thread, a moment after setState
//   S  process needs 8 s, two times
//   L  process needs 14 s, once
//   C  process calls the host's restartComponent, once
//
// With BRIDGE_QUIET=1 it copies its input, and a note sounds for 100 blocks. getLatencySamples gives the
// number of blocks it was asked for. BRIDGE_ENDLESS=1: it has a tail without an end. States:
//   E  the note comes back three times, 15 s after the last one
//   P  it plays by itself when the transport starts
//   N  soft noise all the time, 1e-5
//   Q  softer than anyone can hear, 5e-7
#include <windows.h>
// Windows has a class of this name too
#define IConnectionPoint WindowsConnectionPoint
#include <d2d1.h>
#include <dxgi.h>
#undef IConnectionPoint

#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <mutex>
#include <thread>
#include <vector>

#include <pluginterfaces/base/ibstream.h>
#include <pluginterfaces/base/ipluginbase.h>
#include <pluginterfaces/gui/iplugview.h>
#include <pluginterfaces/vst/ivstaudioprocessor.h>
#include <pluginterfaces/vst/ivstevents.h>
#include <pluginterfaces/vst/ivstprocesscontext.h>
#include <pluginterfaces/vst/ivstcomponent.h>
#include <pluginterfaces/vst/ivsteditcontroller.h>
#include <pluginterfaces/vst/ivstmessage.h>
#include <pluginterfaces/vst/ivstmidicontrollers.h>
#include <pluginterfaces/vst/ivsthostapplication.h>
#include <pluginterfaces/vst/ivstunits.h>

using namespace Steinberg;
using namespace Steinberg::Vst;

static bool on(const char* name) { return std::getenv(name) != nullptr; }

static bool is(const char* name, const char* method) {
    const char* value = std::getenv(name);
    return value && !strcmp(value, method);
}

// One lock for all of the plugin, as many have. So a slow call holds up a quick one.
static std::mutex busy;

static void here(const char* method) {
    if (is("BRIDGE_FREEZE", method)) Sleep(INFINITE);
    if (is("BRIDGE_SLOW", method)) {
        std::lock_guard lock(busy);
        Sleep(16000);
    }
    const char* die = std::getenv("BRIDGE_DIE");
    if (die && !strcmp(die, method)) {
        // File there: only die once. So that the next instance can live.
        const char* once = std::getenv("BRIDGE_DIE_ONCE");
        if (once) {
            HANDLE f = CreateFileA(once, GENERIC_WRITE, 0, nullptr, CREATE_NEW, 0, nullptr);
            if (f == INVALID_HANDLE_VALUE) return;
            CloseHandle(f);
        }
        if (on("BRIDGE_CRASH")) *(volatile int*)0 = 1;
        TerminateProcess(GetCurrentProcess(), 3);
    }
}

static const FUID kCompId(0x50555348, 0x4252, 0x4944, 0x47450001);
static const FUID kCtrlId(0x50555348, 0x4252, 0x4944, 0x47450002);

// What setState gave, else a default. Refuses a state that starts with '!'.
struct State {
    std::vector<char> data;
    tresult set(IBStream* stream) {
        here("setState");
        std::vector<char> all;
        char some[4096];
        int32 n = 0;
        while (stream->read(some, sizeof(some), &n) == kResultOk && n > 0) all.insert(all.end(), some, some + n);
        if (!all.empty() && all[0] == '!') return kResultFalse;
        data = std::move(all);
        return kResultOk;
    }
    tresult get(IBStream* stream) {
        here("getState");
        return stream->write(data.data(), static_cast<int32>(data.size()), nullptr);
    }
};

#define REFS                                                  \
    std::atomic<int32> refs{1};                               \
    uint32 PLUGIN_API addRef() override { return ++refs; }    \
    uint32 PLUGIN_API release() override {                    \
        const int32 left = --refs;                            \
        if (left == 0) delete this;                           \
        return left;                                          \
    }

static IComponentHandler* any_handler = nullptr;
static void CALLBACK be_busy(HWND, UINT, UINT_PTR id, DWORD) {
    KillTimer(nullptr, id);
    Sleep(14000);
}

static IPlugFrame* any_frame = nullptr;
static IPlugView* any_view = nullptr;
static void CALLBACK ask_size(HWND, UINT, UINT_PTR id, DWORD) {
    KillTimer(nullptr, id);
    ViewRect size(0, 0, 200, 100);
    if (any_frame) any_frame->resizeView(any_view, &size);
}

struct Component : IComponent, IAudioProcessor, IConnectionPoint {
    REFS
    int slow_blocks = 0;
    std::atomic_int blocks_left{0};
    // Big: more than a socket takes at once
    State state{std::vector<char>(1 << 20, 'x')};
    virtual ~Component() {}
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        QUERY_INTERFACE(iid, obj, FUnknown::iid, IComponent)
        QUERY_INTERFACE(iid, obj, IPluginBase::iid, IComponent)
        QUERY_INTERFACE(iid, obj, IComponent::iid, IComponent)
        QUERY_INTERFACE(iid, obj, IAudioProcessor::iid, IAudioProcessor)
        QUERY_INTERFACE(iid, obj, IConnectionPoint::iid, IConnectionPoint)
        *obj = nullptr;
        return kNoInterface;
    }
    tresult PLUGIN_API initialize(FUnknown*) override {
        here("initialize");
        if (on("BRIDGE_CHILD")) {
            STARTUPINFOA start{};
            start.cb = sizeof(start);
            PROCESS_INFORMATION info{};
            char cmd[] = "C:\\windows\\system32\\cmd.exe /c pause";
            // false: hands over no Windows handles. Linux files are another matter.
            if (CreateProcessA(nullptr, cmd, nullptr, nullptr, FALSE, CREATE_NEW_CONSOLE, nullptr,
                               nullptr, &start, &info)) {
                WaitForInputIdle(info.hProcess, 3000);
            }
        }
        return kResultOk;
    }
    tresult PLUGIN_API terminate() override {
        here("terminate");
        return kResultOk;
    }
    tresult PLUGIN_API getControllerClassId(TUID id) override {
        kCtrlId.toTUID(id);
        return kResultOk;
    }
    // Stands for a turned knob: changes the state
    tresult PLUGIN_API setIoMode(IoMode mode) override {
        state.data.push_back(static_cast<char>(mode));
        return kResultOk;
    }
    const bool quiet = on("BRIDGE_QUIET");
    std::atomic_uint32_t blocks{0};
    int64 since = 1ll << 40; // samples since the last note
    bool playing = false;
    void sing(ProcessData& data) {
        blocks++;
        const bool plays = data.processContext && data.processContext->state & ProcessContext::kPlaying;
        const bool starts = plays && !playing && mood == 'P';
        playing = plays;
        if (starts) since = 0;
        for (int32 i = 0; data.inputEvents && i < data.inputEvents->getEventCount(); i++) {
            Event event{};
            if (data.inputEvents->getEvent(i, event) == kResultOk && event.type == Event::kNoteOnEvent) since = 0;
        }
        constexpr int64 gap = 15 * 48000;
        const int64 at = mood == 'E' && since < 4 * gap ? since % gap : since;
        const float voice = at < 12800 ? 0.25f : mood == 'N' ? 1e-5f : mood == 'Q' ? 5e-7f : 0;
        since += data.numSamples;
        for (int32 ch = 0; data.numOutputs && ch < data.outputs[0].numChannels; ch++) {
            for (int32 i = 0; i < data.numSamples; i++) {
                const float in = data.numInputs ? data.inputs[0].channelBuffers32[ch][i] : 0;
                data.outputs[0].channelBuffers32[ch][i] = in + voice;
            }
        }
    }
    int32 PLUGIN_API getBusCount(MediaType type, BusDirection dir) override {
        return type == kAudio && (dir == kOutput || quiet) ? 1 : 0;
    }
    tresult PLUGIN_API getBusInfo(MediaType type, BusDirection dir, int32 index, BusInfo& bus) override {
        if (type != kAudio || (dir != kOutput && !quiet) || index != 0) return kInvalidArgument;
        bus = {};
        bus.mediaType = kAudio;
        bus.direction = dir;
        bus.channelCount = 2;
        bus.busType = kMain;
        bus.flags = BusInfo::kDefaultActive;
        return kResultOk;
    }
    tresult PLUGIN_API getRoutingInfo(RoutingInfo&, RoutingInfo&) override { return kNotImplemented; }
    tresult PLUGIN_API activateBus(MediaType, BusDirection, int32, TBool) override { return kResultOk; }
    tresult PLUGIN_API setActive(TBool state) override {
        here("setActive");
        (void)state;
        return kResultOk;
    }
    tresult PLUGIN_API setState(IBStream* stream) override {
        const tresult result = state.set(stream);
        blocks_left = 100;
        mood = state.data.empty() ? 0 : state.data[0];
        if (mood == 'B') SetTimer(nullptr, 0, 10, be_busy);
        if (mood == 'R') SetTimer(nullptr, 0, 10, ask_size);
        return result;
    }
    tresult PLUGIN_API getState(IBStream* stream) override { return state.get(stream); }
    std::atomic_char mood{0};
    void act() {
        const char now = mood;
        if (now == 'G' && --blocks_left == 0) Sleep(INFINITE);
        if (now == 'F') Sleep(INFINITE);
        if (now == 'S') {
            Sleep(8000);
            if (++slow_blocks == 2) mood = 0;
        }
        if (now == 'L') {
            mood = 0;
            Sleep(14000);
        }
        if (now == 'C') {
            mood = 0;
            any_handler->restartComponent(0);
        }
    }

    tresult PLUGIN_API setBusArrangements(SpeakerArrangement*, int32, SpeakerArrangement*, int32) override {
        return kResultOk;
    }
    tresult PLUGIN_API getBusArrangement(BusDirection dir, int32, SpeakerArrangement& arr) override {
        arr = 3;
        return dir == kOutput || quiet ? kResultOk : kInvalidArgument;
    }
    tresult PLUGIN_API canProcessSampleSize(int32 size) override {
        return size == kSample32 ? kResultOk : kResultFalse;
    }
    uint32 PLUGIN_API getLatencySamples() override { return quiet ? blocks.load() : 7; }
    tresult PLUGIN_API setupProcessing(ProcessSetup&) override { return kResultOk; }
    tresult PLUGIN_API setProcessing(TBool) override { return kResultOk; }
    tresult PLUGIN_API process(ProcessData& data) override {
        here("process");
        act();
        if (quiet) {
            sing(data);
            return kResultOk;
        }
        for (int32 bus = 0; bus < data.numOutputs; bus++) {
            for (int32 ch = 0; ch < data.outputs[bus].numChannels; ch++) {
                for (int32 i = 0; i < data.numSamples; i++) data.outputs[bus].channelBuffers32[ch][i] = 0.25f;
            }
        }
        return kResultOk;
    }
    uint32 PLUGIN_API getTailSamples() override { return on("BRIDGE_ENDLESS") ? kInfiniteTail : 9; }

    tresult PLUGIN_API connect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API disconnect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API notify(IMessage*) override { return kResultOk; }
};

// The first screen, as JUCE finds it
static IDXGIOutput* screen() {
    HMODULE dxgi = LoadLibraryA("dxgi.dll");
    auto make = reinterpret_cast<HRESULT(WINAPI*)(REFIID, void**)>(GetProcAddress(dxgi, "CreateDXGIFactory"));
    IDXGIFactory* factory = nullptr;
    IDXGIAdapter* adapter = nullptr;
    IDXGIOutput* output = nullptr;
    if (make && SUCCEEDED(make(__uuidof(IDXGIFactory), reinterpret_cast<void**>(&factory))) &&
        SUCCEEDED(factory->EnumAdapters(0, &adapter)))
        adapter->EnumOutputs(0, &output);
    return output;
}

// A new render target for each drawing, as some plugins do it. Gives the time to make one in ms,
// without the drawing, and 0 if it draws wrong
static double draw() {
    static HDC paper = [] {
        HDC dc = CreateCompatibleDC(nullptr);
        BITMAPINFO info{{sizeof(BITMAPINFOHEADER), 64, -64, 1, 32, BI_RGB}};
        void* bits;
        SelectObject(dc, CreateDIBSection(dc, &info, DIB_RGB_COLORS, &bits, nullptr, 0));
        return dc;
    }();
    static ID2D1Factory* factory = [] {
        using Make = HRESULT(WINAPI*)(D2D1_FACTORY_TYPE, REFIID, const D2D1_FACTORY_OPTIONS*, void**);
        auto make = reinterpret_cast<Make>(GetProcAddress(LoadLibraryA("d2d1.dll"), "D2D1CreateFactory"));
        ID2D1Factory* factory = nullptr;
        if (make) make(D2D1_FACTORY_TYPE_SINGLE_THREADED, __uuidof(ID2D1Factory), nullptr, reinterpret_cast<void**>(&factory));
        return factory;
    }();
    if (!factory) return 0;
    D2D1_RENDER_TARGET_PROPERTIES how{};
    how.pixelFormat = {DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_IGNORE};
    LARGE_INTEGER start, end, second;
    LONGLONG time = 0;
    QueryPerformanceFrequency(&second);
    constexpr int most = 6;
    for (int i = 0; i < most; i++) {
        ID2D1DCRenderTarget* target = nullptr;
        QueryPerformanceCounter(&start);
        if (FAILED(factory->CreateDCRenderTarget(&how, &target))) return 0;
        QueryPerformanceCounter(&end);
        if (i) time += end.QuadPart - start.QuadPart; // the first one makes the device too
        const RECT all{0, 0, 64, 64};
        const D2D1_COLOR_F blue{0, 0, 1, 1}, green{0, 1, 0, 1};
        const D2D1_RECT_F half{0, 0, 32, 64};
        ID2D1SolidColorBrush* brush = nullptr;
        target->BindDC(paper, &all);
        target->CreateSolidColorBrush(&green, nullptr, &brush);
        target->BeginDraw();
        target->Clear(&blue);
        if (brush) target->FillRectangle(&half, brush);
        const bool good = target->EndDraw() == S_OK && GetPixel(paper, 10, 10) == RGB(0, 255, 0) &&
                          GetPixel(paper, 50, 10) == RGB(0, 0, 255);
        if (brush) brush->Release();
        target->Release();
        SetPixel(paper, 10, 10, 0);
        if (!good) return 0;
    }
    return 1000.0 * time / second.QuadPart / (most - 1);
}

struct View : IPlugView {
    REFS
    HWND window = nullptr;
    IPlugFrame* frame = nullptr;
    IPlugFrame* last = nullptr;
    // The threads can outlive us
    std::shared_ptr<std::atomic_bool> stop = std::make_shared<std::atomic_bool>(false);
    std::vector<std::thread> resizers;
    IDXGIOutput* output = on("BRIDGE_VBLANK") ? screen() : nullptr;
    // Without yabridge's help. With another answer, Wine can do it now
    HRESULT before = output ? output->WaitForVBlank() : S_OK;
    const char* direct2d = std::getenv("BRIDGE_DIRECT2D");
    // Of the first editor: the ones after it are quick from the start
    double slow = [this] {
        static double slow = direct2d && !strcmp(direct2d, "early") ? draw() : 0;
        return slow;
    }();
    virtual ~View() { quiet(); }
    void quiet() {
        *stop = true;
        for (auto& thread : resizers) thread.detach();
        resizers.clear();
    }
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        QUERY_INTERFACE(iid, obj, FUnknown::iid, IPlugView)
        QUERY_INTERFACE(iid, obj, IPlugView::iid, IPlugView)
        *obj = nullptr;
        return kNoInterface;
    }
    tresult PLUGIN_API isPlatformTypeSupported(FIDString type) override {
        return strcmp(type, kPlatformTypeHWND) ? kResultFalse : kResultOk;
    }
    tresult PLUGIN_API attached(void* parent, FIDString) override {
        here("attached");
        if (on("BRIDGE_VBLANK")) {
            const auto start = GetTickCount();
            bool all = output != nullptr;
            for (int i = 0; all && i < 30; i++) all = output->WaitForVBlank() == S_OK;
            const auto time = GetTickCount() - start;
            fprintf(stderr, "vblank: before %08lx, all %d, 30 in %lu ms\n", before, all, time);
            if (!all || time < 300 || time > 3000) return kResultFalse;
        }
        if (direct2d) {
            // late: there is no time to compare with, only the drawing
            const double limit = strcmp(direct2d, "early") ? 1e9 : slow / 3;
            const double time = draw();
            fprintf(stderr, "direct2d: before %.2f ms, now %.2f ms\n", slow, time);
            if (time <= 0 || time > limit) return kResultFalse;
        }
        window = CreateWindowExA(0, "STATIC", "bridge test", WS_CHILD | WS_VISIBLE, 0, 0, 200, 100,
                                 static_cast<HWND>(parent), nullptr, nullptr, nullptr);
        if (on("BRIDGE_RESIZE") && frame) {
            for (int i = 0; i < atoi(std::getenv("BRIDGE_RESIZE")); i++) {
                resizers.emplace_back([f = last, view = this, stop = stop] {
                    while (!*stop) {
                        ViewRect size(0, 0, 200, 100);
                        f->resizeView(view, &size);
                    }
                });
            }
        }
        return window ? kResultOk : kResultFalse;
    }
    tresult PLUGIN_API removed() override {
        here("removed");
        quiet();
        DestroyWindow(window);
        if (on("BRIDGE_LATE") && last) {
            std::thread([f = last, view = this] {
                Sleep(150);
                ViewRect size(0, 0, 200, 100);
                f->resizeView(view, &size);
            }).detach();
        }
        return kResultOk;
    }
    tresult PLUGIN_API onWheel(float) override { return kResultOk; }
    tresult PLUGIN_API onKeyDown(char16, int16, int16) override { return kResultOk; }
    tresult PLUGIN_API onKeyUp(char16, int16, int16) override { return kResultOk; }
    tresult PLUGIN_API getSize(ViewRect* size) override {
        *size = ViewRect(0, 0, 200, 100);
        return kResultOk;
    }
    tresult PLUGIN_API onSize(ViewRect*) override { return kResultOk; }
    tresult PLUGIN_API onFocus(TBool) override { return kResultOk; }
    tresult PLUGIN_API setFrame(IPlugFrame* f) override {
        frame = f;
        if (f) {
            last = any_frame = f;
            any_view = this;
            f->addRef();
        }
        return kResultOk;
    }
    tresult PLUGIN_API canResize() override { return kResultOk; }
    tresult PLUGIN_API checkSizeConstraint(ViewRect*) override { return kResultOk; }
};

struct Controller : IEditController, IEditController2, IConnectionPoint, IMidiMapping, IUnitInfo {
    REFS
    State state{{'c', 't', 'l'}};
    IComponentHandler* handler = nullptr;
    IComponentHandler* last = nullptr;
    std::atomic_bool stop{false};
    std::vector<std::thread> storm;
    virtual ~Controller() { quiet(); }
    void quiet() {
        stop = true;
        for (auto& thread : storm) thread.join();
        storm.clear();
    }
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        QUERY_INTERFACE(iid, obj, FUnknown::iid, IEditController)
        QUERY_INTERFACE(iid, obj, IPluginBase::iid, IEditController)
        QUERY_INTERFACE(iid, obj, IEditController::iid, IEditController)
        QUERY_INTERFACE(iid, obj, IEditController2::iid, IEditController2)
        QUERY_INTERFACE(iid, obj, IConnectionPoint::iid, IConnectionPoint)
        QUERY_INTERFACE(iid, obj, IMidiMapping::iid, IMidiMapping)
        QUERY_INTERFACE(iid, obj, IUnitInfo::iid, IUnitInfo)
        *obj = nullptr;
        return kNoInterface;
    }
    tresult PLUGIN_API initialize(FUnknown*) override {
        here("ctrlInitialize");
        return kResultOk;
    }
    tresult PLUGIN_API terminate() override {
        quiet();
        if (on("BRIDGE_LATE") && last) {
            std::thread([h = last] {
                Sleep(150);
                h->performEdit(0, 0.5);
            }).detach();
        }
        return kResultOk;
    }
    tresult PLUGIN_API setComponentState(IBStream*) override { return kResultOk; }
    tresult PLUGIN_API setState(IBStream* stream) override { return state.set(stream); }
    tresult PLUGIN_API getState(IBStream* stream) override { return state.get(stream); }
    int32 PLUGIN_API getParameterCount() override { return 2; }
    tresult PLUGIN_API getParameterInfo(int32 index, ParameterInfo& info) override {
        if (index < 0 || index > 1) return kInvalidArgument;
        info = {};
        info.id = index;
        info.title[0] = u'P';
        info.flags = ParameterInfo::kCanAutomate;
        return kResultOk;
    }
    tresult PLUGIN_API getParamStringByValue(ParamID, ParamValue, String128 string) override {
        string[0] = u'v';
        string[1] = 0;
        return kResultOk;
    }
    tresult PLUGIN_API getParamValueByString(ParamID, TChar*, ParamValue& value) override {
        value = 0.5;
        return kResultOk;
    }
    ParamValue PLUGIN_API normalizedParamToPlain(ParamID, ParamValue value) override { return value; }
    ParamValue PLUGIN_API plainParamToNormalized(ParamID, ParamValue value) override { return value; }
    ParamValue PLUGIN_API getParamNormalized(ParamID) override {
        here("getParamNormalized");
        std::lock_guard lock(busy);
        return 0.5;
    }
    tresult PLUGIN_API setParamNormalized(ParamID, ParamValue value) override {
        if (on("BRIDGE_RESTART")) return handler->restartComponent(0);
        state.data.push_back(static_cast<char>(value * 100));
        return kResultOk;
    }
    tresult PLUGIN_API setComponentHandler(IComponentHandler* h) override {
        handler = h;
        if (h) {
            last = any_handler = h;
            h->addRef();
        }
        if (h && on("BRIDGE_STORM") && storm.empty()) {
            for (int i = 0; i < 4; i++) {
                storm.emplace_back([this, i] {
                    while (!stop) handler->performEdit(i & 1, 0.5);
                });
            }
        }
        return kResultOk;
    }
    IPlugView* PLUGIN_API createView(FIDString) override {
        here("createView");
        return new View;
    }
    tresult PLUGIN_API setKnobMode(KnobMode) override { return kResultOk; }
    tresult popup(TBool only_check) {
        if (!only_check) CreateWindowExA(0, "STATIC", "bridge test box", WS_POPUP | WS_VISIBLE, 0, 0, 90, 60, nullptr, nullptr, nullptr, nullptr);
        return kResultOk;
    }
    tresult PLUGIN_API openHelp(TBool only_check) override { return popup(only_check); }
    tresult PLUGIN_API openAboutBox(TBool only_check) override { return popup(only_check); }

    tresult PLUGIN_API connect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API disconnect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API notify(IMessage*) override { return kResultOk; }

    tresult PLUGIN_API getMidiControllerAssignment(int32, int16, CtrlNumber, ParamID& id) override {
        id = 1;
        return kResultOk;
    }

    int32 PLUGIN_API getUnitCount() override { return 1; }
    tresult PLUGIN_API getUnitInfo(int32, UnitInfo& info) override {
        info = {};
        return kResultOk;
    }
    int32 PLUGIN_API getProgramListCount() override { return 1; }
    tresult PLUGIN_API getProgramListInfo(int32, ProgramListInfo& info) override {
        info = {};
        return kResultOk;
    }
    tresult PLUGIN_API getProgramName(ProgramListID, int32, String128 name) override {
        name[0] = u'n';
        name[1] = 0;
        return kResultOk;
    }
    tresult PLUGIN_API getProgramInfo(ProgramListID, int32, Vst::CString, String128) override { return kResultFalse; }
    tresult PLUGIN_API hasProgramPitchNames(ProgramListID, int32) override { return kResultFalse; }
    tresult PLUGIN_API getProgramPitchName(ProgramListID, int32, int16, String128) override { return kResultFalse; }
    UnitID PLUGIN_API getSelectedUnit() override { return 0; }
    tresult PLUGIN_API selectUnit(UnitID) override { return kResultOk; }
    tresult PLUGIN_API getUnitByBus(MediaType, BusDirection, int32, int32, UnitID&) override { return kResultFalse; }
    tresult PLUGIN_API setUnitProgramData(int32, int32, IBStream*) override { return kResultFalse; }
};

struct Combined : Component, Controller {
    uint32 PLUGIN_API addRef() override { return Component::addRef(); }
    uint32 PLUGIN_API release() override { return Component::release(); }
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        return Component::queryInterface(iid, obj) == kResultOk ? kResultOk : Controller::queryInterface(iid, obj);
    }
    tresult PLUGIN_API initialize(FUnknown* host) override { return Component::initialize(host); }
    tresult PLUGIN_API terminate() override { return Controller::terminate(); }
    tresult PLUGIN_API setState(IBStream* stream) override { return Component::setState(stream); }
    tresult PLUGIN_API getState(IBStream* stream) override { return Component::getState(stream); }
    tresult PLUGIN_API connect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API disconnect(IConnectionPoint*) override { return kResultOk; }
    tresult PLUGIN_API notify(IMessage*) override { return kResultOk; }
};

struct Factory : IPluginFactory3 {
    uint32 PLUGIN_API addRef() override { return 1; }
    uint32 PLUGIN_API release() override { return 1; }
    tresult PLUGIN_API queryInterface(const TUID iid, void** obj) override {
        QUERY_INTERFACE(iid, obj, FUnknown::iid, IPluginFactory)
        QUERY_INTERFACE(iid, obj, IPluginFactory::iid, IPluginFactory)
        QUERY_INTERFACE(iid, obj, IPluginFactory2::iid, IPluginFactory2)
        QUERY_INTERFACE(iid, obj, IPluginFactory3::iid, IPluginFactory3)
        *obj = nullptr;
        return kNoInterface;
    }
    tresult PLUGIN_API getFactoryInfo(PFactoryInfo* info) override {
        strcpy(info->vendor, "push-hack");
        return kResultOk;
    }
    int32 PLUGIN_API countClasses() override { return 2; }
    tresult PLUGIN_API getClassInfo(int32 index, PClassInfo* info) override {
        *info = {};
        (index ? kCtrlId : kCompId).toTUID(info->cid);
        info->cardinality = PClassInfo::kManyInstances;
        strcpy(info->category, index ? kVstComponentControllerClass : kVstAudioEffectClass);
        strcpy(info->name, "Bridge Test");
        return kResultOk;
    }
    tresult PLUGIN_API getClassInfo2(int32, PClassInfo2*) override { return kNotImplemented; }
    tresult PLUGIN_API getClassInfoUnicode(int32, PClassInfoW*) override { return kNotImplemented; }
    // Asks for the name, so that the host sees which process got the context
    tresult PLUGIN_API setHostContext(FUnknown* context) override {
        IHostApplication* app = nullptr;
        if (context) context->queryInterface(IHostApplication::iid, reinterpret_cast<void**>(&app));
        if (!app) return kResultFalse;
        String128 name;
        return app->getName(name);
    }
    tresult PLUGIN_API createInstance(FIDString cid, FIDString iid, void** obj) override {
        here("create");
        FUnknown* made = nullptr;
        if (kCompId == FUID::fromTUID(cid)) {
            made = on("BRIDGE_COMBINED") ? static_cast<IComponent*>(new Combined) : new Component;
        } else if (kCtrlId == FUID::fromTUID(cid)) {
            made = static_cast<IEditController*>(new Controller);
        } else {
            return kInvalidArgument;
        }
        const tresult result = made->queryInterface(iid, obj);
        made->release();
        return result;
    }
};

extern "C" {
#ifdef BRIDGE_GONE
__declspec(dllimport) void gone();
#endif
__declspec(dllexport) bool InitDll() {
#ifdef BRIDGE_GONE
    gone();
#endif
    here("module");
    return !on("BRIDGE_NOLOAD");
}
__declspec(dllexport) bool ExitDll() { return true; }
__declspec(dllexport) IPluginFactory* PLUGIN_API GetPluginFactory() {
    static Factory factory;
    return &factory;
}
}
