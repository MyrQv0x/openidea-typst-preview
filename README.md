# Typst Preview

An [OpenIDEA](https://github.com/l0ng-ai/openidea) plugin that shows the pages of a `.typ` document beside the
editor and refreshes them when you save.

## Requirements

[`typst`](https://github.com/typst/typst) on your `PATH`. Tested on Linux with typst 0.15.1; Windows and macOS are untested.

## Use

- Open a `.typ` file: the preview opens beside it. The tab strip switches between editor, preview or both.
- **Typst Preview: Set as Main File** (editor right-click menu or Find Action) makes the previews of every file in
  that folder and below show this document. Use it for a report split into chapters.
- **Typst Preview: Clear Main File** goes back to previewing the open file.

## Permissions

| Permission      | Why                                                                                              |
| --------------- | ------------------------------------------------------------------------------------------------ |
| `process:typst` | Runs `typst compile` on your document. This is high risk: it runs a program on your machine.     |
| `events`        | Hears that a file was saved, to refresh the preview.                                             |

The rendered pages are written to the plugin's private folder, not into your project. The plugin itself uses no
network; `typst` downloads the packages a document imports.

## Limits

- The preview shows the saved files, not unsaved typing.
- No preview in a project that is not trusted. Remote projects are not supported.
- Rendered pages stay in the plugin's private folder until you uninstall it: up to twice the size of each
  previewed document as SVG.
- OpenIDEA pins the approved `typst` by its content, so after a `typst` update you have to allow it again.
- The project folder is the Typst root, so a path that starts with `/` is read from there.

## Build

```sh
cargo test
openidea-plugin build   # dist/plugin.wasm, validated like an install
openidea-plugin link    # load this folder in the IDE, then Settings › Plugins
```

Use the `openidea-plugin` of the latest OpenIDEA release.
