# Subsync Studio

[![Linux CI and release](https://github.com/isac322/subsync-studio/actions/workflows/ci.yml/badge.svg)](https://github.com/isac322/subsync-studio/actions/workflows/ci.yml)

Match SRT subtitles to dialogue, preview the result and save a new MKV without re-encoding. Subsync Studio is a Rust and GPUI desktop application for Linux. The interface is in Korean.

## 자막 맞추기

1. MKV 영상이나 SRT 자막을 창에 놓으세요. 같은 폴더에서 이름이 같은 파일을 찾아 작업 목록에 추가합니다. 이름이 다르면 영상과 자막을 함께 선택하거나 파일 정보에서 연결하세요.
2. 기본 오디오로 분석합니다. 다른 트랙을 쓰려면 파일 정보에서 선택하세요. 분석 중에는 먼저 해당 작업을 취소하세요.
3. 초반, 중반, 후반 대사를 재생해 싱크를 확인하세요. `−`와 `+`로 50ms씩 조절할 수 있습니다.
4. **자막 넣어 저장**을 누르면 영상 옆에 `.ko.mkv` 파일이 생깁니다. 원본 파일은 유지합니다. 저장 전에 새 자막을 다시 읽어 시간과 내용을 확인합니다.

여러 편을 한 번에 넣으면 CPU, 메모리와 디스크 상태에 따라 작업을 배분합니다. 설정에서 자동 저장과 동시 작업 수를 바꿀 수 있습니다. 미리보기에서 지원되는 하드웨어 디코더를 자동으로 선택합니다.

## Install

Download the x86-64 package and `SHA256SUMS` from [Releases](https://github.com/isac322/subsync-studio/releases). Verify your download with `sha256sum --ignore-missing -c SHA256SUMS`. Install the local file with `sudo apt install ./subsync-studio-*-x86_64.deb` or `sudo dnf install ./subsync-studio-*-x86_64.rpm`. Some distributions require additional multimedia repositories for FFmpeg, MKVToolNix or libmpv.

On Arch Linux, install [subsync-studio-bin](https://aur.archlinux.org/packages/subsync-studio-bin) from the AUR for the released binary, or [subsync-studio](https://aur.archlinux.org/packages/subsync-studio) to build it from source.

For Nix with flakes enabled, run `nix run github:isac322/subsync-studio`. To build locally, run `nix build .#subsync-studio`. A development shell is available with `nix develop`.

### Build from source

Use Rust 1.101.0 from `rust-toolchain.toml`, a C/C++ toolchain, pkg-config, XCB, xkbcommon with X11 support, Wayland and fontconfig development files. The GUI needs Vulkan, a Korean font and a working desktop file chooser portal. Install FFmpeg (including ffprobe), MKVToolNix (mkvmerge and mkvextract), and libmpv for playback. On Arch Linux, install `base-devel rust ffmpeg mkvtoolnix-cli mpv libxkbcommon-x11 libxcb wayland vulkan-icd-loader noto-fonts-cjk` and your GPU driver. KDE Plasma uses `xdg-desktop-portal-kde`.

```sh
cargo build --locked --release
PREFIX="$HOME/.local" scripts/install.sh
```

Make sure `~/.local/bin` is in the desktop session's PATH. Open Subsync Studio in the application launcher or run `subsync-studio movie.mkv movie.srt`. File associations are registered without changing the default video player. Subsequent launches send files to the running application over the session bus.

| Action | Keyboard |
| --- | --- |
| Open, save, save as | Ctrl+O, Ctrl+S, Ctrl+Shift+S |
| Play or pause, seek five seconds | Space, Left/Right |
| Select or remove a job | Up/Down, Delete |
| Preferences, help, quit | Ctrl+Comma, F1, Ctrl+Q |

## Timing limits

The app fits a time offset and a constant playback-rate difference. When a suitable embedded subtitle index is available, it checks candidate timings against selected audio samples across the film. Otherwise it samples dialogue in eight parts of the selected audio track and analyzes the full stream only when the samples disagree or are too sparse. Audio checks are statistical and can miss local edits, especially between samples. If one offset cannot fit subtitles made for a different cut, the app looks for sections with their own offsets, in order and up to the length of the film, so it can follow extended editions. Most of the dialogue must match speech clearly. It warns about sections that do not. It also reports an error where the video is longer, because added dialogue has no subtitles, and a warning where the subtitles are longer. Lines from scenes the video lacks are removed and listed. These results are never saved automatically or in a batch, so check the dialogue around each cut. Unclear cuts, sparse speech or short subtitles can still cause rejection. Review before saving, especially with dubbed tracks. Existing tracks are retained, including any existing Korean tracks.

## Development and packaging

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release -- --include-ignored
```

The media tests generate their own clips with FFmpeg and require libx264, libmpv, MKVToolNix and a system font. `scripts/packages.sh` builds Debian and RPM packages from the release binary using nFPM 2.49.2. The [CI workflow](.github/workflows/ci.yml) checks the sources, tests, Linux packages and Nix flake on every change.

CI mounts the build tools and compiled dependencies from snapshots, so a change compiles only what it touches. The [Snapshots workflow](.github/workflows/snapshots.yml) builds them in the background after a dependency or toolchain change on `main`, and twice a week also for the versions Dependabot will propose next. Without a matching snapshot, CI starts from the closest one and takes longer.

To release, set the version in `Cargo.toml`, `Cargo.lock` and the AppStream metadata, merge it and push a matching `vX.Y.Z` tag. The [release workflow](.github/workflows/release.yml) builds the packages, requires passing CI on `main` for the same commit and publishes checksummed artifacts.

### AUR publishing
The Arch packages for [building from source](packaging/aur) and for the [released binary](packaging/aur-bin) live on `main`. Once GitHub publishes a release, [AUR publishing](.github/workflows/aur.yml) downloads the tagged source and the released archive, updates the checksums, regenerates `.SRCINFO` with `makepkg` and checks the packages with `namcap`. A new version resets `pkgrel` to 1. The workflow commits changes to `main` after tagging so the checksum never refers to an archive containing its own digest.
Only the two files of each package and their subtree history go to its AUR `master` branch. Divergent history, older versions and checksum changes for an existing version stop publication. The `aur` GitHub environment holds the dedicated `AUR_SSH_PRIVATE_KEY` secret. Its public key must be registered with the AUR maintainer account.
The release workflow starts AUR publishing on `main` but does not wait for it. To retry it, run **Actions → AUR publishing → Run workflow** on `main` with the latest release tag and publishing enabled. Leave publishing disabled for a simulation.

Licensed under [GPL-3.0-or-later](LICENSE). Subsync Studio is independent of the KDE project and other similarly named subtitle applications.
