# Third-party notices

Dub Fitter is licensed under the GNU AGPL-3.0 (see [LICENSE](LICENSE)). It
includes or builds on the following third-party work, under its own licences.

| What | Where | Licence |
|---|---|---|
| [libsoxr](https://sourceforge.net/projects/soxr/) 0.1.3, © 2007–2018 robs@users.sourceforge.net | `crates/resample/libsoxr`, linked statically | LGPL-2.1-or-later (`LICENCE` and `COPYING.LGPL` in that folder; `licenses\libsoxr` in the release zip). Modified: `rint.h` and `soxr-config.h` changed, unused files removed |
| Ooura FFT and Bessel function (part of libsoxr), © 1996–2001 Takuya Ooura | `crates/resample/libsoxr/fft4g.c`, `dbesi0.c` | permissive, see the source headers |
| UnRAR source, © Alexander Roshal | through the `unrar_sys` crate, linked statically | UnRAR licence: free to use, but not for recreating the RAR compression algorithm (`licenses\unrar` in the release zip) |
| [FrequencyWords](https://github.com/hermitdave/FrequencyWords) by Hermit Dave (OpenSubtitles 2018), trimmed to the 15,000 most frequent Ukrainian word forms | `crates/ads/assets/uk_common.txt` | [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); the list stays under this licence, not the AGPL |
| [IBM Plex Sans](https://github.com/IBM/plex) | bundled into the GUI | SIL OFL 1.1 (`ui/public/licenses`; `licenses\fonts` in the release zip) |
| [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono) | bundled into the GUI | SIL OFL 1.1 (`ui/public/licenses`; `licenses\fonts` in the release zip) |

## UnRAR exception

Additional permission under GNU AGPL version 3 section 7:

> If you modify Dub Fitter, or any covered work, by linking or combining it with
> the UnRAR source code by Alexander Roshal (or a modified version of it),
> containing parts covered by the terms of the UnRAR licence, the licensors of
> Dub Fitter grant you additional permission to convey the resulting work.
> Corresponding Source for a non-source form of such a combination shall include
> the source code for the parts of UnRAR used as well as that of the covered
> work.

## Other packages and tools

The Rust crates and npm packages are listed, with exact versions, in
`Cargo.lock` and `ui/package-lock.json`; each carries its own licence. The
release zip has their licence texts, and the one of Microsoft's WebView2 loader
(`crates/desktop/licenses`), in `licenses\packages.txt`.

External tools (FFmpeg, MKVToolNix, eac3to, deew, qaac and others) are **not**
part of this repository or its releases. The app downloads them from the
locations in `crates/tools/tools.lock.toml` when you ask it to. Dolby Encoding
Engine and Apple's CoreAudio libraries are proprietary and come from the user or
their vendor. Product names are trademarks of their owners.
