# Write a plugin recipe

A recipe tells Push Manager how to install one plugin with its presets. The
[Plugins page](vst3-on-push3.md#the-plugins-page) does not offer recipes: users bring plugins in
with **Add...**. A recipe is used only for a plugin that is on the Push already, for example to get
missing presets, and in tests. The recipes are in
[`hacks/push-manager/src/plugins/recipes.json`](../hacks/push-manager/src/plugins/recipes.json).
The file is built into the `push-manager` binary, so a new recipe comes with a new
release.

## The rules

- **A fixed version.** A recipe names one version of one file, with its size in bytes
  and its SHA-256. A "latest" address is not allowed. If the file changes, the hash is
  wrong and nothing is installed.
- **Nothing is redistributed by this repo.** No plugin, no preset, no sample goes into
  this repository or its releases. The Push downloads each file from the maker's own
  address.
- **A plain download.** The address must be `https`, and it must work with no login, no
  cookie and no form. A redirect must be `https` too, and there can be 5 at most.
- **Tested on a Push.** The plugin must be a Linux x86_64 `.vst3` that works with glibc
  2.35, or a 64-bit Windows VST3 (see [below](#a-windows-plugin)). Install it on a Push, restart Live, load it, play it, and load one of its
  presets. The newest version is not always the right one: Vital 1.6.0 needs a newer
  glibc, and 1.5.5 works.
- **The licence allows it.** Read the licence of the plugin and of the presets before
  you link to them.

## Example

```json
{
  "id": "my-synth",
  "name": "My Synth",
  "kind": "synth",
  "homepage": "https://example.com",
  "package": {
    "url": "https://example.com/downloads/my-synth-1.2.0-linux.zip",
    "version": "1.2.0",
    "sha256": "<64 hex digits, lower case>",
    "size": 12345678,
    "bundles": ["MySynth/My Synth.vst3"],
    "class_ids": ["<32 hex digits, upper case>"]
  },
  "presets": [
    {"name": "Factory", "from": "MySynth/presets/**"},
    {
      "name": "Extra",
      "from": "**/*.vstpreset",
      "url": "https://example.com/downloads/extra-presets.zip",
      "sha256": "<64 hex digits, lower case>",
      "size": 234567
    }
  ]
}
```

## Fields

| Field | Meaning |
|---|---|
| `id` | A short, unique name in lower case. It must not start with `user-`. Never change it: the state file on each Push uses it. |
| `name` | The name on the page. It is also the folder for the presets, under `Plugin Presets` in the User Library. For a Linux plugin it must be the name of the first bundle without `.vst3`. Never change it. |
| `kind` | Text on the row: `synth` or `effect`. |
| `homepage` | The maker's web site, `https`. The page links to it. |
| `package.url` | Where the plugin's file is. |
| `package.version` | The version of that file. When you change it, a Push that has the plugin keeps its version, and the page does not offer the new one. To get it, the user presses **Remove**, then **Keep it**, then **Restart Live**. **Get presets** also brings it, if a set is missing. |
| `package.sha256` | The SHA-256 of the file, lower case. |
| `package.size` | The exact size in bytes. The page shows it before the download. |
| `package.system` | `windows` for a Windows plugin. Leave it out for Linux. |
| `package.bundles` | The `.vst3` folders inside the file, as full paths with `/`. No `*` and no `?`. All of them are installed. |
| `package.class_ids` | Class IDs of the plugin. At least one of them must be in the package. If not, the install stops: the file holds another plugin. |
| `presets` | The preset sets. The list can be empty. |
| `presets[].name` | The name of the set. It is also the name of its folder. It must be unique in the recipe. Never change it: a set with a new name counts as missing. |
| `presets[].from` | Which files are presets. `*` and `?` stay in one folder, `**` goes through folders. The path starts at the top of the archive. |
| `presets[].url`, `sha256`, `size` | For a set with its own download. Give all three. Leave out all three when the presets are inside the package. |

The package and the preset files can be a `.zip`, `.deb`, `.tar.gz`, `.tar.xz` or
`.tar`. A `.deb` must hold `data.tar`, `data.tar.gz` or `data.tar.xz`. Only the bundles
and the files that match `from` are unpacked. The limits are the same as on the page: the free
space but the last 1 GB, and 20,000 files in one job.

Push Manager reads these presets: `.vital` and `.vitalbank` (Vital), `.fxp` (Surge XT),
`.h2p` (Diva), `.vpreset` (Valhalla Supermassive) and `.vstpreset` (any plugin). For another format, add a reader to
`hacks/push-manager/src/plugins/helper/formats.py`, with a test in `test_formats.py`. If you know where the plugin itself looks for presets, add the way back
to `original()` there, and the folder to `PLACES` in `daemon/src/plugins/originals.rs`.

## A Windows plugin

With `"system": "windows"`, the package must hold exactly one installer (`.exe`, made with Inno Setup
or NSIS, or `.msi`), and no login may be needed. Push Manager runs it without a window. If that does not
work, the user has to click through it, so do not add such a plugin. The paths in the recipe
are then not those in the package, but those after the installer:

| Path | What |
|---|---|
| `vst3/<Name>.vst3` | The plugins that it installed. Use these for `bundles` |
| `files/<path on drive C>` | All other files that it installed. Use these in `presets[].from` |

Example: `"from": "files/ProgramData/Maker/Synth/Presets/**"`. **Install** works only while Windows
plugins are on. The recipe `supermassive` is an example.

## Find the values

Size and SHA-256, on a Mac or on Linux:

```bash
wc -c < my-synth-1.2.0-linux.zip
shasum -a 256 my-synth-1.2.0-linux.zip
```

The class ID is the `uid` of the plugin. Copy the `.vst3` to a folder on the Push, for
example `/data/recipe-test`, and run from the root of this repo:

```bash
ssh root@push.local "python3 - info '/data/recipe-test/My Synth.vst3'" \
    < hacks/push-manager/src/pluginracks/plugin_info.py
```

This also shows if the plugin loads on the Push. Delete the folder after that.

## Before you send it

1. `recipes_valid` in `hacks/push-manager/daemon/src/plugins/install/tests.rs` checks the
   fields and counts the recipes. Change the number there.
2. Run `make -C hacks/push-manager test-rust`.
3. Build Push Manager and install the plugin on a Push from nothing. Check that both the
   plugin and its presets show in **Add Device > Plugins**.
4. Add the plugin to the table in [vst3-on-push3.md](vst3-on-push3.md#install-a-plugin)
   and to `CHANGELOG.md`. Commit the new `push-manager` binary in the same commit.
