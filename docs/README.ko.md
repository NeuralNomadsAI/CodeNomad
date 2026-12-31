# CodeNomad

[English](../README.md) · [Français](README.fr.md) · [Deutsch](README.de.md) · [Español](README.es.md) · [Русский](README.ru.md) · [日本語](README.ja.md) · [简体中文](README.zh-CN.md) · **한국어** · [עברית](README.he.md) · [Türkçe](README.tr.md) · [नेपाली](README.ne.md)

## 개발자를 위한 네이티브 Rust 기반 OpenCode 워크스페이스

**CodeNomad (`v2.1.2`)**는 GPU 가속 네이티브 Rust 인터페이스와 상시 실행되는 독립형 Rust 서버(`codenomad-rs`)를 결합한 OpenCode 데스크톱, 웹, 모바일 워크스페이스입니다. 단일 Rust 코드베이스로 **Windows, macOS(Apple Silicon 및 Intel `x64`), Linux, WebAssembly 브라우저, Android, iOS**를 지원하며, OpenCode 내부에 플러그인을 설치할 필요도 없고 런타임에 Node.js나 npm도 필요하지 않습니다.

> OpenCode는 엔진을 제공하고, CodeNomad는 워크스페이스를 제공합니다.

![CodeNomad 데모: 재귀 Missions, 실시간 메시지 필터, 분할 Git Diff, 내장 웹 미리보기 및 네이티브 데스크톱 설정](screenshots/codenomad-2.0-tour.gif)

*CodeNomad 인터페이스(Classic 다크 팔레트, 데모 데이터).*

[CodeNomad 다운로드](https://codenomad.neuralnomadsai.org/en/download.html) · [공식 문서 (10개 언어 지원)](https://codenomad.neuralnomadsai.org/) · [최신 안정판 v2.1.2](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest) · [GitHub에서 영문 가이드 읽기](help/en/index.md)

---

## CodeNomad v2.1.2의 주요 특징

- **OpenCode 플러그인 제로 및 상시 실행 Rust 서버**: **OpenCode `v2.6.7` 이상**을 지원합니다. 에이전트 도구, Missions, 할당량 복구, 히스토리 조회가 모두 `codenomad-rs` 서버에서 직접 실행되므로 OpenCode 내부에 플러그인을 설치할 필요가 없습니다(이전 플러그인 파일은 최초 실행 시 자동 정리됩니다). 호스트 컴퓨터가 켜져 있는 한 데스크톱 창을 닫아도 에이전트와 Missions가 계속 실행되며, 서버 재시작 후에도 창이 자동으로 재연결되어 작성 중인 초안, 열린 파일, 대화 상자가 유지됩니다.
- **단일 창 멀티 백엔드와 Remote Control(원격 제어)**: 하나의 창 안에서 로컬 저장소와 페어링된 여러 원격 서버의 프로젝트를 탭으로 나란히 열 수 있으며, 새 프로젝트, 클론, 임시 탭, 설정은 활성 탭의 서버에 자동 귀속됩니다. 인바운드 포트 개방, 비밀번호, VPN 없이 종단간 암호화 [OpenTunnel](https://github.com/anomalyco/opentunnel) 릴레이로 **Remote Control**을 켜거나, LAN / Tailscale에서 **직접 HTTPS 페어링**(호스트가 인증서 만료 전 `2.1.2`로 업데이트된 경우 30일 인증서 갱신 후에도 페어링 유지, 기기 관리 및 해지는 **Settings → Remote Access**)을 사용할 수 있습니다.
- **재귀 Missions(미션)와 실시간 노드 뷰**: 하나의 대화에 담기 어려운 장기 작업을 코디네이터 에이전트에게 맡겨 의존성 있는 하위 작업으로 분할하고 네이티브 OpenCode 세션에 병렬 위임할 수 있습니다. 작업 흐름을 그래프로 보는 실시간 **Node view(노드 뷰)**, **Playbooks**(`custom`, `debug`, `wayfinder`, `delivery`, `compare`), 반복 스케줄, 이벤트 트리거 실행, 근거 포함 결과 보고를 지원합니다.
- **Direct(다이렉트) 스레드 및 Telegram / Discord / Slack 채팅 연동**: **Direct** 채널에서 에이전트의 짧은 보고와 질문 폼을 한곳에서 확인하고 Markdown과 이미지/파일 첨부(최대 10개 파일, 총 20 MiB)로 응답할 수 있습니다. **Settings → Chat**에서 **Telegram, Discord, Slack** 봇 브리지를 통합 설정할 수 있으며(앱의 10개 표시 언어 지원), 공인 주소나 포트 개방 없이 어디서나 답장할 수 있습니다.
- **음성 입력, 실시간 받아쓰기 및 음성 통화**: **Settings → Providers → Voice**에서 음성 공급자를 한 번에 설정합니다. 데스크톱과 모바일의 실시간 음성 통화(Gemini Live / OpenAI Realtime), 응답 읽어주기, OpenAI `gpt-live-transcribe` 실시간 스트리밍 받아쓰기, Windows 음성 입력, Android 12+ 온디바이스 시스템 받아쓰기, 데스크톱 오프라인 로컬 Hex 받아쓰기를 지원합니다.
- **세션 관리, 전체 히스토리 검색 및 Git 워크트리**: 중첩 세션 패밀리 탐색, 대화 분기, JSON 대화 가져오기/내보내기, 프로젝트 및 워크트리 전체 히스토리 검색과 타임라인 미리보기, Git 워크트리 생성 및 전환, 인라인 및 분할 Diff, `/btw` 보조 질문, 공급자 할당량 재설정 시 자동 재시도 및 계정 순환을 제공합니다. `.codenomad/design/`은 기본적으로 Git 추적에서 제외됩니다.
- **탭별 독립 웹 미리보기, 패널 확장 및 SideCars**: 두 탭이 같은 대화를 열더라도 각 탭이 독립된 웹 미리보기 주소와 크기를 유지하며, 페어링된 원격 기기에서도 호스트 미리보기를 열 수 있습니다. Windows(WebView2), macOS(WKWebView), Linux(X11/XWayland의 WebKitGTK 4.1), Android WebView에서 내장 네이티브 미리보기를 제공하며, 샌드박스 JS/TS 우측 패널 확장(**Design** 포함)과 신뢰할 수 있는 웹 도구 **SideCars**를 지원합니다.
- **개발자 작업 흐름에 맞춘 확장성**: 창별 프로필과 초안 및 읽기 위치 보존, 명령 팔레트, 단축키 설정, 라이트/다크 색상 팔레트, 10개 UI 언어와 CJK 글꼴 및 Linux X11 IME(`fcitx5`, `rime`) 지원을 제공합니다.

---

## 시작하기

### 데스크톱 및 모바일 앱

최신 안정판(`v2.1.2`)은 [다운로드 페이지](https://codenomad.neuralnomadsai.org/en/download.html) 또는 [GitHub Releases](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)에서 받을 수 있습니다. 프리뷰(`vX.Y.Z-dev-*`)와 알파 빌드도 같은 Releases 페이지에 게시됩니다.

| 플랫폼 | 패키지 | 아키텍처 | 비고 |
| --- | --- | --- | --- |
| Windows | `CodeNomad-windows-x64-<version>-setup.exe` | x64 | 사용자별 설치 프로그램, Windows 10 이상, WebView2 미리보기 |
| macOS | `CodeNomad-macos-<arch>-<version>.app.tar.gz` | Apple Silicon (`arm64`), Intel (`x64`) | `CodeNomad.app` 압축 해제, WKWebView 미리보기(macOS 14+ 프로필별 격리) |
| Linux | `CodeNomad-linux-<arch>-<version>.AppImage` | x64, arm64 | x64는 Ubuntu 22.04(glibc 2.35+), arm64는 Ubuntu 24.04(glibc 2.39+), X11/XWayland에서 WebKitGTK 4.1 |
| Android | `CodeNomad-android-arm64-<version>.apk` | arm64 | Android 8.0(API 26) 이상, 서명된 APK(QR 스캐너 및 앱 내 업데이트 지원) |
| iOS | `CodeNomad-ios-<version>-unsigned.ipa` | arm64 | iOS 16 이상, 사이드로딩용 미서명 패키지 |

**패키지 관리자로 설치:**

- **Windows (WinGet, `2.1.2`)**:

```powershell
winget install NeuralNomadsAI.CodeNomad
```

- **Arch Linux (AUR, 커뮤니티 유지보수)**: [`codenomad-bin`](https://aur.archlinux.org/packages/codenomad-bin)(`x86_64`) 패키지를 설치할 수 있습니다.

**Linux AppImage 실행:** 배포판의 GTK 3 및 WebKitGTK 4.1 런타임 라이브러리를 먼저 설치한 뒤 실행하세요(다운로드한 실제 파일명으로 변경).

```bash
appimage=./CodeNomad-linux-x64-2.1.2.AppImage
chmod +x "$appimage"
"$appimage"
```

FUSE가 없는 환경(예: 컨테이너)에서는 `--appimage-extract-and-run` 옵션으로 실행하세요. 데스크톱 패키지에는 `CodeNomad`, `codenomad-rs`, WebAssembly 웹 번들(`public/`)이 모두 포함되어 있으며 서명 검증 기반 앱 내 업데이트를 지원하고 Node.js나 npm이 필요하지 않습니다.

**Intel Mac (`macos-x64`)** 사용자는 [Intel Mac용 OpenCode + CodeNomad 가이드](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)를 참고하세요.

### 독립형 서버 (`codenomad-rs`)

임의의 호스트에서 `codenomad-rs`를 실행하고 데스크톱 앱, WebAssembly 브라우저, Android / iOS 모바일 앱에서 연결할 수 있습니다.

**원커맨드 설치**(최신 안정판 `codenomad-rs` 및 `public/` WebAssembly 번들 설치):

```sh
# Linux / macOS
curl -fsSL https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.sh | sh

# Windows (PowerShell)
irm https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad/main/scripts/install-server.ps1 | iex
```

**헤드리스 Remote Control**(비밀번호 및 인바운드 포트 불필요):

```bash
codenomad-rs serve --remote-control
```

터널이 준비되면 터미널에 일회용 페어링 링크와 QR 코드가 출력됩니다. 추가 기기는 `codenomad-rs pair`로 페어링하고, 서버 업그레이드는 `codenomad-rs --upgrade`로 수행합니다. 로컬 부트스트랩 토큰이나 직접 LAN HTTPS 연결이 필요하면 `codenomad-rs serve --generate-token`을 사용하세요. 전체 CLI 플래그와 TLS 설정은 [독립형 서버 가이드](help/en/server.md)에서 확인할 수 있습니다.

---

## 요구 사항 및 OpenCode V2

- **[OpenCode V2](https://opencode.ai/v2/docs/)**: **2.6.7** 이상이 필요합니다. 초기 설정 또는 **Settings → OpenCode**에서 설치하거나 호스트에서 `codenomad-rs opencode install`을 실행할 수 있습니다. CodeNomad는 터미널과 동일한 공유 OpenCode 서비스를 사용하므로 탭이나 창을 닫아도, **File → Quit Completely**로 `codenomad-rs`를 종료해도 OpenCode 서비스 자체는 계속 실행됩니다.
- **[Git](https://git-scm.com/downloads)**: 저장소 작업, Diff, 워크트리를 위해 백엔드 `PATH`에 필요합니다(Windows 백엔드는 WSL 내부의 Git만으로는 충족되지 않습니다). Git이 없어도 폴더 전용 모드로 로컬 폴더를 열어 대화를 진행할 수 있습니다.
- **Node.js / npm 불필요**: 데스크톱 릴리스와 독립형 서버 모두 런타임 의존성이 없습니다.

---

## SideCars

SideCars를 사용하면 서버 호스트 루프백(`127.0.0.1:<port>`)에서 실행 중인 신뢰할 수 있는 웹 도구(예: OpenVSCode Server, `ttyd`)를 CodeNomad 탭 안에서 바로 열 수 있습니다. 서비스를 별도로 실행한 뒤 **Settings → SideCars**에서 등록하세요. 로컬 SideCars는 앱과 동일한 권한으로 실행되므로 신뢰하는 서비스만 추가해야 합니다. 자세한 내용은 [Browser Automation](../dev-docs/BROWSER_AUTOMATION.md)을 참고하세요.

---

## 문제 해결

<details>
<summary><strong>macOS: "CodeNomad.app이 손상되어 열 수 없습니다"</strong></summary>

미공증 아카이브에 대한 macOS Gatekeeper 격리 속성 때문입니다. 다운로드 출처를 확인한 뒤 격리 속성을 제거하세요.

```bash
xattr -dr com.apple.quarantine "/Applications/CodeNomad.app"
```

Intel Mac에서는 첫 실행 시 **시스템 설정 → 개인정보 보호 및 보안**도 확인하세요.
</details>

<details>
<summary><strong>Linux: FUSE 미지원 환경 또는 WebKitGTK 미리보기 문제</strong></summary>

FUSE가 없는 환경에서는 다음처럼 실행합니다.

```bash
./CodeNomad-linux-x64-2.1.2.AppImage --appimage-extract-and-run
```

내장 WebKitGTK 미리보기는 X11 또는 XWayland 세션이 필요합니다. NVIDIA DMA-BUF/GBM 렌더링 문제가 발생하면 아래 환경 변수를 시도해 보세요.

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./CodeNomad-linux-x64-2.1.2.AppImage
```
</details>

---

## 소스 빌드 및 기여

CodeNomad는 Rust를 중심으로 구축되어 있습니다(소스 빌드에는 Rust `1.99.1`, Git 및 플랫폼별 빌드 도구가 필요하며, 독립형 서버 소스는 [`packages/server-rs`](../packages/server-rs)에 있습니다). 데스크톱, WebAssembly, 모바일 패키징과 PR 워크플로는 [BUILD.md](../BUILD.md) 및 [CONTRIBUTING.md](../CONTRIBUTING.md)를 참고하세요.

---

## 가이드, 벤치마크 및 주요 링크

- [CodeNomad 제품 페이지 및 문서 (10개 언어)](https://codenomad.neuralnomadsai.org/)
- [최신 안정판 다운로드 (GitHub Releases)](https://github.com/NeuralNomadsAI/CodeNomad/releases/latest)
- [CodeNomad 2.1 제로 플러그인 아키텍처 및 벤치마크 분석](https://neuralnomadsai.org/blog/codenomad-2-1-zero-plugin-architecture-and-benchmarks/)
- [CodeNomad vs OpenCode Desktop 비교 가이드](https://neuralnomadsai.org/compare/codenomad-vs-opencode-desktop/)
- [Intel Mac (`macos-x64`)용 OpenCode 및 CodeNomad 가이드](https://neuralnomadsai.org/blog/intel-mac-coding-agent-opencode-codenomad/)
- [안정판 릴리스 변경 로그 (Changelog)](https://neuralnomadsai.org/changelog/)

---

## 커뮤니티

[![GitHub stars](https://img.shields.io/github/stars/NeuralNomadsAI/CodeNomad?style=flat-square&label=GitHub%20stars)](https://github.com/NeuralNomadsAI/CodeNomad)

<a href="https://www.star-history.com/?repos=NeuralNomadsAI%2FCodeNomad&amp;type=date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date&amp;theme=dark" />
    <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
    <img alt="CodeNomad star history" src="https://api.star-history.com/chart?repos=NeuralNomadsAI/CodeNomad&amp;type=date" />
  </picture>
</a>

---

**[Neural Nomads](https://neuralnomadsai.org)가 ♥로 제작** · [MIT 라이선스](../LICENSE) · [개인정보 처리방침](../PRIVACY.md) · [코드 서명 정책](../CODE_SIGNING.md)
