# super-airpods 源码和构建指南 / Source and rebuild guide

自 2026-12-26 起，Liu223344 与贡献者基于 Yurcek 的 wair-pods v0.5.4 修改开发 super-airpods。
上游 WPods 的作者为 fpndev (rimjoeh)。本项目使用 GNU GPL 第 3 版，第三方组件保留各自的许可。

Since 2026-12-26, Liu223344 and contributors have modified Yurcek's wair-pods v0.5.4, derived
from WPods by fpndev (rimjoeh). The application is GPL-3.0-only. Individual dependencies
retain their own licenses. See LICENSE.txt (LICENSE in Git) and THIRD-PARTY-NOTICES.txt.

## 获取对应源码 / Find the matching source

在 https://github.com/Liu223344/super-airpods/releases 选择安装包对应的版本。
下载该版本的 Source code (zip) 和同页的依赖源码。请使用对应标签中的构建脚本和锁文件。
缺少文件时可在 https://github.com/Liu223344/super-airpods/issues 反馈，注明版本及文件名。

Choose the release matching the installer at https://github.com/Liu223344/super-airpods/releases .
Download the source archive for that tag and the dependency sources alongside the installer.
Use the scripts and lockfiles from that revision. For a missing file, report the version and
filename at https://github.com/Liu223344/super-airpods/issues .

On Windows x64, install stable Rust (MSVC), Visual Studio C++ tools, the Windows SDK,
Inno Setup and the native prerequisites listed in the tagged README and native/PROVENANCE.txt.
Run "cargo fetch --locked" and then "pwsh -File ./build.ps1" from the source root.
The two installer names in releases from 0.6.0 onward refer to the same build.

## 音频库 / Audio libraries

- FFmpeg 7.1.5 (LGPL-2.1-or-later). https://ffmpeg.org/releases/ffmpeg-7.1.5.tar.xz
  See native/build-ffmpeg.ps1 and native/build-ffmpeg.sh for the build and configure options.
  Run "pwsh -File ./native/build-ffmpeg.ps1" to build the DLLs.
- Builds containing soft_oal.dll use OpenAL Soft 1.25.2 (GNU Library GPL v2).
  https://github.com/kcat/openal-soft/tree/1.25.2
  See the upstream CMake instructions and native/build-openal.ps1 for the Win64 SDK and adapter.
  OpenAL Soft was not included in 0.6.1.
- You may replace the dynamically loaded libraries with compatible builds and reverse engineer
  the application for debugging those modifications. Close the app first and retain the DLL names.
- See native/PROVENANCE.txt for pinned inputs and THIRD-PARTY-NOTICES.txt for credits, including
  the LibrePods material used in builds with head tracking.

## 发布检查 / Before distribution

Run "pwsh -File ./tools/release-sources.ps1 -Revision HEAD" from a clean checkout
of the exact commit used to build the installer. For older releases, pass the original tag.
Upload the files printed by the script alongside the installers. Append the generated
source instructions to the release notes. Verify downloads without signing in and keep
matching sources available while distributing binaries. If a binary was built with local
changes, include those changes and rebuild from a recorded revision before publishing.
