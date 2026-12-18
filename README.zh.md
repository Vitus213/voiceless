<p align="center">
  <img src="docs/images/console-live.png" alt="Voiceless 控制台实时页：录音中，带按键、实时波形、转写文本和引擎状态条" width="760">
</p>

<p align="center">
  <strong>面向 NixOS 与 Wayland 的实时语音输入 —— 单个 Rust 二进制，一个快捷键。</strong><br>
  <a href="README.md">English</a> · <a href="README.zh.md">中文</a>
</p>

<p align="center">
  <a href="https://github.com/Vitus213/voiceless/actions"><img src="https://img.shields.io/github/actions/workflow/status/Vitus213/voiceless/ci.yml?style=flat&colorA=222222&colorB=3FB950" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Vitus213/voiceless?style=flat&colorA=222222&colorB=58A6FF" alt="License"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-DEA584?style=flat&colorA=222222&logo=rust&logoColor=white" alt="Rust"></a>
  <a href="https://nixos.org"><img src="https://img.shields.io/badge/NixOS-5277C3?style=flat&colorA=222222&logo=nixos&logoColor=white" alt="NixOS"></a>
  <a href="https://pipewire.org"><img src="https://img.shields.io/badge/audio-PipeWire-7EB9D6?style=flat&colorA=222222" alt="PipeWire"></a>
</p>

Voiceless 通过 PipeWire 以 16 kHz 单声道 PCM16 录音，边说边转写。默认使用 DashScope 云端实时识别，也支持本地 Sherpa-ONNX 流式 Paraformer。停录后，通过 `wtype` 或剪贴板把最终文本输入焦点窗口。CLI 可作为单个二进制运行。

**快速开始**

```bash
nix run github:Vitus213/voiceless -- doctor   # 检查录音和文字输入工具
nix run github:Vitus213/voiceless -- stream   # 说话，按 Ctrl-C，Voiceless 注入文本
```

目录：[适配](#适配) · [安装](#安装) · [首次运行](#首次运行) · [命令](#命令) · [配置](#配置) · [模式与注入](#模式与注入) · [历史、录音与 Web 控制台](#历史录音与-web-控制台) · [模型目录](#模型目录) · [设计](#设计) · [从 type4me-linux 迁移](#从-type4me-linux-迁移) · [开发](#开发)

## 适配

| 层 | 要求 | 说明 |
| --- | --- | --- |
| 系统 | NixOS 或 Linux，`x86_64` 或 `aarch64` | flake 仅声明这两个 system |
| 显示服务器 | Wayland | 注入用 `wtype`，剪贴板方式与兜底用 `wl-copy` |
| 音频 | PipeWire | 以 16 kHz 单声道 PCM16 采集。使用 `pw-record`，Ubuntu 22.04 等旧版 PipeWire 通过 GStreamer 的 `pipewiresrc` 采集 |
| 合成器快捷键 | XDG Desktop Portal `GlobalShortcuts`（尽力而为） | 无门户时 `dev.voiceless.Daemon` D-Bus 总线可用；Home Manager 模块自带 Sway 绑定 |
| 云端 ASR | DashScope 实时端点（`qwen3-asr-flash-realtime`） | 需要 API key |
| 本地 ASR | Sherpa-ONNX 流式 Paraformer（`streaming-paraformer-bilingual-zh-en`） | 用 `voiceless model install` 安装，常驻进程加载模型时校验 |
| 批量 ASR | DashScope 多模态或本地 SenseVoice | 供 `transcribe` 与 `record` 使用 |

公开发行包面向 Linux Wayland。Apple Silicon macOS 和 Windows x64 安装包正在进行桌面验收。 [候选包实测](docs/non-nix-distribution.md#020-桌面候选包验收)

## 安装

### Bun

在使用 glibc 的 Linux 上，用 `bun add -g voiceless` 安装，用 `voiceless update` 升级。
x86-64 平台包内置 Vulkan GGUF 后端，ARM64 包用 Sherpa-ONNX 在 CPU 上推理。
录音和桌面工具由系统提供，模型通过 `voiceless model install` 下载。

### Linux 独立压缩包

独立安装从 [GitHub Releases](https://github.com/Vitus213/voiceless/releases) 下载对应的压缩包，从 Release 元数据取得 SHA-256，核对后再解包。
进入解压目录，带上同一摘要运行 `./bin/voiceless install /path/to/archive.tar.gz --sha256 DIGEST`。
命令入口为 `~/.local/bin/voiceless`。用 `voiceless update` 升级，用 `voiceless update --rollback` 切回本机保留的上一版。

更新后，等录音结束再重启常驻服务，新程序才会接管。Nix 或 Home Manager 安装继续由对应的 flake 或 profile 升级。 [分发方案](docs/non-nix-distribution.md)

### 通过 Nix 运行

```bash
nix run github:Vitus213/voiceless -- doctor
```

x86-64 Linux 的 Vulkan 版本可用 `nix run github:Vitus213/voiceless#voiceless-vulkan -- doctor` 启动。

### 本地检出运行

```bash
nix run . -- doctor
```

### 通过 flake overlay 安装

把 input 与包加入 NixOS 或 home 配置：

```nix
{
  inputs.voiceless.url = "github:Vitus213/voiceless";

  outputs = { nixpkgs, voiceless, ... }: {
    # 例如 environment.systemPackages 或 home.packages：
    home.packages = [ voiceless.packages.${system}.voiceless ];
    # 或：nixpkgs.overlays = [ voiceless.overlays.default ]; 之后用 pkgs.voiceless
  };
}
```

### 通过 Home Manager 安装

flake 提供 `homeManagerModules.default`。模块完成以下任务：

- 安装包。
- 管理 `~/.config/voiceless/config.toml`。
- 运行 headless daemon（可选）。
- 添加 Sway 快捷键（可选）。

```nix
{
  inputs.voiceless.url = "github:Vitus213/voiceless";

  imports = [ inputs.voiceless.homeManagerModules.default ];

  programs.voiceless = {
    enable = true;
    settings.asr.streaming_backend = "local-offline";  # 或 "cloud-realtime"、"doubao-realtime"、"local-streaming"
    settings.local.model = "qwen3-asr-1.7b-gguf";      # 见「模型目录」
    service.enable = true;                             # 常驻 `voiceless daemon`
    overlay.enable = true;                             # eww 浮层显示实时文字（contrib/eww-overlay）
    shortcuts.sway.enable = true;                      # $mod+Shift+d 切换录音
  };
}
```

不要把 API 密钥写进 `settings`：Home Manager 生成的文件放在所有用户可读的 Nix store 里，而 Voiceless 拒绝加载含 `api_key` 或 `access_key` 且权限宽于 `0600` 的文件。使用云端后端时，让 `settings` 留空，自己以 `0600` 权限写 `~/.config/voiceless/config.toml`，或者通过 Web 控制台把密钥写进该文件。

`shortcuts.sway` 只添加 Sway 绑定。GlobalShortcuts 门户后端在 NixOS 层配置。无门户时 daemon 仍通过 D-Bus 工作。

### 源码构建（开发）

```bash
nix develop
cargo test --all-targets
cargo fmt && cargo clippy --all-targets --all-features -- -D warnings
nix flake check -L
```

开发 shell 提供 `cargo`、`pipewire`、`wtype`、`wl-clipboard` 以及 Sherpa-ONNX 与 ONNX 运行时库。`SHERPA_ONNX_LIB_DIR` 已预设。

## 首次运行

1. 运行 `voiceless doctor` 查看本机选用的录音工具、文字注入和数据目录检查结果。Ubuntu 22.04 录音需要 `pipewire-bin`、`gstreamer1.0-tools` 和 `gstreamer1.0-pipewire`。
2. 运行 `voiceless stream`。
3. 说话。
4. 按一次 Ctrl-C。Voiceless 停止采集并注入最终文本。
5. 或按两次 Ctrl-C。Voiceless 取消，不注入任何文本。

停止规则：

- 第一次 Ctrl-C（或第二次热键激活、采集结束）停止采集。Voiceless 冲刷尾帧、发送一次完成信号、注入一次最终文本。
- 第二次 Ctrl-C 或 SIGTERM 取消会话。Voiceless 不注入任何部分文本。

配置文件为 `~/.config/voiceless/config.toml`。解析器严格：未知键报错。含 `api_key` 的文件权限必须不宽于 0600。

```toml
[asr]
streaming_backend = "cloud-realtime"   # 或 "local-streaming"

[cloud]
api_key = "sk-..."
realtime_endpoint = "wss://dashscope.aliyuncs.com/api-ws/v1/realtime"
realtime_model = "qwen3-asr-flash-realtime"
```

使用本地后端时，先安装模型一次：

```bash
voiceless model install streaming-paraformer-bilingual-zh-en
voiceless stream --backend local-streaming
```

## 命令

| 命令 | 说明 |
| --- | --- |
| `voiceless stream` | 实时录音转写。选项：`--backend`、`--mode`、`--json`、`--no-inject` |
| `voiceless transcribe <wav>` | 转写一个 WAV 文件（云端 DashScope 或本地 SenseVoice） |
| `voiceless record --seconds N` | 录音 N 秒后转写 |
| `voiceless model list\|install\|import\|check\|remove` | 管理目录模型，导入兼容的本地 GGUF 文件。 |
| `voiceless mode list\|reload\|add\|update\|remove` | 管理文本处理模式 |
| `voiceless history list\|delete\|export\|totals\|usage` | 查询识别历史（SQLite） |
| `voiceless web` | 打开 Web 控制台。`--no-open` 只打印网址，`--port` 可覆盖配置的端口。 |
| `voiceless history serve` | 不启动 daemon 时单独提供 Web 控制台（无实时页）。选项：`--host`、`--port`。默认：`http://127.0.0.1:8790` |
| `voiceless daemon` | 运行常驻 daemon：启动时加载一次本地模型（会话不再等待模型加载），在 D-Bus 导出 `dev.voiceless.Daemon.Controller`，并把每个会话事件作为 `Event` 信号广播。选项：`--mode`（默认 `quick`）、`--no-inject` |
| `voiceless ctl toggle\|start\|stop\|cancel\|repaste\|status\|watch` | 控制 daemon。`toggle --mode raw` 直出识别原文，`repaste` 将最近一次完成的结果重贴到当前窗口。 |
| `voiceless doctor` | 检查依赖与数据目录 |
| `voiceless install ARCHIVE --sha256 DIGEST` | 校验独立发布包并安装到用户目录 |
| `voiceless update [--rollback]` | 升级当前 Bun 或独立安装。独立安装可回滚到本机保留的上一版。 |
| `voiceless benchmark asr\|latency` | 运行 CER 与 stop→inject 延迟门禁。缺凭据或 Wayland 注入环境时报告 skip，不报告通过 |

## 配置

完整键参考。所有键可选，下列为默认值：

```toml
[asr]
streaming_backend = "cloud-realtime"   # cloud-realtime | doubao-realtime | local-streaming | local-offline
# fallback_backend = "doubao-realtime" # 主引擎打不开时（缺模型、无密钥、断网）改用的引擎
batch_backend = "cloud"                # cloud | local（SenseVoice）
# local_model_dir / batch_model_dir：覆盖托管模型位置

[cloud]
api_key = ""                           # 云端后端必需；文件权限必须 0600
base_url = "https://dashscope.aliyuncs.com"
model = "qwen3-asr-flash-2026-02-10"
timeout_seconds = 60.0
realtime_endpoint = "wss://dashscope.aliyuncs.com/api-ws/v1/realtime"
realtime_model = "qwen3-asr-flash-realtime"

[doubao]                               # 火山引擎（豆包）大模型流式语音识别
endpoint = "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async"
api_key = ""                           # 新版控制台：APP Key（X-Api-Key）
app_key = ""                           # 旧版控制台：App ID ……
access_key = ""                        # ……和 Access Token
resource_id = "volc.seedasr.sauc.duration"  # Seed ASR 2.0；1.0 用 volc.bigasr.sauc.*；并发计费用 .concurrent
enable_itn = true
enable_punc = true
enable_ddc = false                     # 语义顺滑（去掉语气词）
enable_nonstream = false               # 每句二遍识别，确认文本更准
# end_window_size = 800                # 静音多少毫秒判定一句结束
hotwords = []                          # 例如 ["Voiceless", "NixOS"]

[local]                                # local-offline：离线模型 + VAD 分段
model = "qwen3-asr-1.7b-gguf"          # qwen3-asr-1.7b-gguf | qwen3-asr-0.6b-gguf（需带 GGUF 引擎的软件包）
                                       # qwen3-asr-0.6b-int8 | sense-voice-int8（CPU，Sherpa-ONNX）
# provider = "vulkan"                  # cpu | cuda | vulkan | auto（GGUF 模型）
num_threads = 4                        # 仅 Sherpa-ONNX 模型使用
partial_interval_ms = 500              # 首次出字后的目标刷新间隔
fast_preview = false                   # Qwen ONNX 或 GGUF 搭配 SenseVoice CPU 实时预览
denoise = false                        # 用 GTCRN 降噪和限幅增益后再检测与识别
max_segment_seconds = 30.0             # 单段最长秒数，超过强制切分（GGUF ≤ 60，Sherpa ≤ 25）
hotwords = []                          # 仅 Qwen3-ASR 支持

[text]                                 # 每次最终识别结果的清理，所有模式都生效
remove_fillers = true                  # 删除所有“呃”和单独成句的“嗯”，并修正标点
strip_trailing_period = false          # 去掉末尾一个“。”/“.”（适合聊天框）
hotwords = []                          # 既用于识别时的热词偏置，也按拼音纠正读音相近的片段（中文 ≥ 2 字）
hotword_threshold = 0.9                # 1.0 = 音节完全相同；zh/z、n/l、前后鼻音等混淆每个记 0.8
# [[text.replacements]]                # 精确替换，按顺序
# from = "receive test"
# to = "resume text"
# [[text.rules]]                       # 正则替换，按顺序，在精确替换之后
# pattern = '(\d+)点(\d+)分'
# replace = "$1:$2"

[hotkey]                               # daemon 通过 evdev 读取的按键（用户需在 `input` 组）
# key = "KEY_SCROLLLOCK"               # 按住说话，点按开始或停止；也可以是组合键，如 "Ctrl+KEY_F8"
# hold_key = "Ctrl+KEY_F6"             # 组合键：Ctrl、Alt、Shift、Super 之一或多个，加一个 KEY_
# toggle_key = "Ctrl+KEY_F7"
# cancel_key = "Ctrl+KEY_RIGHTMETA"    # Ctrl+Win：只含修饰键的组合，左右 Win 均可，先按哪个都行
# raw_key = "Ctrl+KEY_F9"
# repaste_key = "Ctrl+KEY_F10"
mode = ""                              # 直接按下时的模式；为空则用 `voiceless daemon --mode`
ctrl_mode = "prompt-optimize"          # 按住 Ctrl 再按单键时的模式
hold_threshold_ms = 350

[audio]
pause_media = true                     # 录音时暂停正在播放的 MPRIS 播放器，结束后恢复
cues = false                           # 用 pw-play 播放开始/结束的提示音
# source = "alsa_input.…"             # PipeWire 麦克风节点名，省略时跟随系统默认
# overlay = false                      # 隐藏桌面已启用的 Eww 录音浮层

[inject]
prefer = "wtype"                       # wtype | clipboard | fcitx5 | copy
wtype_command = "wtype"
wl_copy_command = "wl-copy"
paste_command = "-M ctrl -k v"         # 传给 paste_tool 的粘贴按键参数
paste_tool = "wtype"                    # 粘贴按键提供者：wtype | xdotool | ...
focus_command = ""                     # 可选：粘贴前先把目标窗口提到前台
x11_clipboard_command = ""             # 可选：把文本镜像到 X11 剪贴板（如 "xsel --clipboard --input"）；注入后会还原原剪贴板
clipboard_fallback = true
timeout_seconds = 10.0
preedit = true                         # prefer = "fcitx5" 时：识别中的文字以带下划线的预编辑显示在输入框里
terminal_paste_command = "-M ctrl -M shift -k v"  # 终端的粘贴按键：带换行的文本在终端里只粘贴，不逐键输入
terminal_apps = []                     # 额外视为终端的应用标识或窗口类

[processing]
provider = "none"                      # none | openai-compatible | ollama
base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1"  # 百炼 OpenAI 兼容端点
model = "deepseek-v4-flash-0731"       # 整理/识别模型（云端识别）
api_key = ""                           # 直接写入密钥；优先于 api_key_env
api_key_env = ""                       # 存放密钥的环境变量名（备选）
prompt = ""                            # 可选：覆盖「提示词优化」的整理提示词模板（含 {text}）
timeout_seconds = 30.0

[history]
enabled = true
save_audio = true                      # 每次成功会话保留一份 WAV
```

#### ASR 迁移

- `cloud-vad` 改为 `asr.streaming_backend = "cloud-realtime"`，并配置 DashScope 实时识别凭据。
- `sensevoice-vad` 改为 `asr.streaming_backend = "local-offline"` 和 `local.model = "sense-voice-int8"`，启动前安装对应模型。
- 删除 `asr.final_backend`。最终文字由选定的实时后端生成。
- `fake`、`qwen3-sherpa` 和 `hybrid` 等已停用的批量值改为 `cloud` 或 `local`。`sensevoice` 仍可作为 `local` 的别名，使用 `asr.batch_model_dir`。

`[inject]` 决定最终文本如何到达焦点窗口。`prefer = "wtype"` 使用 Wayland 虚拟键盘。`prefer = "clipboard"` 先用 `wl-copy` 复制文本，再合成 `paste_command` 按键。无根 Xwayland 可用 `x11_clipboard_command`（例如 `xsel --clipboard --input`）镜像选区。`prefer = "fcitx5"` 通过 Voiceless 桥接模块提交。`clipboard_fallback = true` 时，输入工具未能启动或桥接模块发出请求前不可用，才会尝试剪贴板。上屏结果无法确认时保留文本，供用户主动重贴。

听写会核对录音开始时的窗口。在 Linux 上，Voiceless 通过 Niri（`niri msg --json focused-window`）、单席位 Sway（`swaymsg`）或原生 X11（`xdotool`）读取窗口标识。其他桌面上的单行文本也可用 Fcitx5 核对原输入框。焦点变化或目标无法确认时，控制台保留文字，用户可复制或运行 `voiceless ctl repaste`。已识别的终端用 `terminal_paste_command` 粘贴带换行的文本。`prefer = "copy"` 将结果放到剪贴板。交付状态为 `committed`、`unconfirmed`、`copied` 或 `not-delivered`。

更新 Voiceless 时一起更新 Fcitx5 桥接模块，即可将听写绑定到录音开始时的输入上下文。

### Fcitx5 桥接模块

`fcitx5-bridge/` 是一个很小的 Fcitx5 模块。它在 Fcitx5 自己的总线名（`org.fcitx.Fcitx5`）的 `/voiceless` 上暴露 `dev.voiceless.Fcitx5Bridge1`：`CommitString(s) -> (b, s)` 把文本提交到当前焦点输入上下文（并替换掉桥接模块显示的预编辑）；`SetPreedit(s) -> (b, s)` 在那里显示带下划线的预编辑（支持的程序直接显示在输入框内，否则显示在 Fcitx5 面板）；`ClearPreedit() -> (b, s)` 清除预编辑；`Status() -> (b, s)` 只报告当前焦点、无副作用。`inject.preedit = true` 时，识别中的文字会跟着你说话实时显示在输入框里，最终文本替换它；两者走同一条有序的 D-Bus 通道，过时的预编辑不会出现在上屏之后。请通过 overlay 用你正在运行的 Fcitx5 构建它，并加入 Fcitx5 addons：

```nix
nixpkgs.overlays = [ voiceless.overlays.default ];
i18n.inputMethod.fcitx5.addons = [ pkgs.voiceless-fcitx5-bridge ];
```

然后重启 Fcitx5，设置 `prefer = "fcitx5"`，运行 `voiceless doctor`；其中 `fcitx5 bridge` 一项会调用 `Status`。

桥接模块还统计你亲手打字的数量，按天计数，供其他工具与语音统计对照。手动打字只指逐键输入：输入法上屏（Rime 等）计入 `ime_chars`，输入法直接放行的可打印按键计入 `direct_chars`，两者之和就是手动总量。通过 Fcitx5 自己的粘贴路径到达输入框的文本，即剪贴板历史、QuickPhrase 和 Unicode 临时模式，单独记在 `paste_chars` 里，永远不算手动打字。应用程序自己处理的 `Ctrl+V` 根本不会经过 Fcitx5，因此哪里都不计。一律不计：桥接模块自身的提交（Voiceless 注入）、密码框，以及带 Ctrl、Alt、Super 或 Hyper 的按键。只保留按天的计数，从不保存文本本身，存放在 `$XDG_DATA_HOME/voiceless/typing_stats.json`（权限 `0600`，保留最近 90 天），`GetTypingStats` 以 JSON 返回。Fcitx5 不是输入法的地方敲的键，它看不到。

`voiceless-ui --summary-json` 以 `manual_today_chars`、`manual_week_chars`、`manual_total_chars` 和 `spark7_manual` 报告手动总量，旁边以 `paste_today_chars`、`paste_week_chars`、`paste_total_chars` 和 `spark7_paste` 报告粘贴字数；语音占比仍是语音对比逐键打字。GPUI 总览卡片、Web 控制台和 Noctalia 面板都在手动数量下方单独一行显示今天的粘贴字数。

## 模式与注入

手动选择优先，其次用按顺序匹配的第一条应用或网站规则，最后用默认模式。`quick` 运行本地清理，`raw` 直接交付识别原文。启用模式的模型步骤后，文字会发给 `[processing]` 的 `base_url` 和 `model`。步骤失败时保留识别原文并显示原因。

在**模式与提示词**页排序步骤，用样本文字查看每步结果。Rhai 脚本接收 `text` 并返回字符串。编辑或导入脚本后由用户授权，在独立进程内限时执行。

```sh
voiceless mode preview --app-id kitty --project docs --json --text 'SDK /tmp/v1'
```

使用 OpenCode 时，在模式页允许本机预览，然后将 `["voiceless", "mode", "mcp"]` 配成 OpenCode 的本机 MCP 命令。允许网站上下文后，可用 `voiceless stream --site docs.example.com` 指定主机名。回执会显示应用或网站上下文的来源。

## 历史、录音与 Web 控制台

听写成功后，Voiceless 把 16 kHz 单声道 PCM16 WAV 写入 `~/.local/share/voiceless/audio/`，每分钟约 1.92 MB。在 `[history]` 设置 `save_audio = false` 可只保存文字。旧历史库会原地迁移，缺少录音的旧条目仍可搜索。Unix 上的数据库权限为 `0600`。

`[history]` 的 `audio_days` 和 `text_days` 分别控制录音与文字的保留天数，默认值 `0` 表示一直保留到手动删除。历史页可预览清理范围，也可按勾选条目或当前筛选导出文本、Markdown、CSV 和 JSON。需要录音时可一并导出 ZIP。删除条目时会删除对应的自有录音。

开启 `save_failed_audio = true` 可从独立恢复区取回失败会话的录音，默认保留 7 天、最多 512 MB，由 `failed_audio_days` 和 `failed_audio_mb` 控制。Unix 上目录权限为 `0700`，文件为 `0600`。可回放、丢弃或提交本地转写。主动取消会丢弃录音。

运行 `voiceless web` 在浏览器中打开控制台。地址由 `[console]` 的 `host` 和 `port` 决定，默认为 <http://127.0.0.1:8790/>。
daemon 运行时可使用实时录音控制。没有 daemon 时，命令会提供历史和设置页面，退出命令即关闭。`voiceless web --no-open` 可只打印网址。

![控制台历史页（演示数据）：按天分组；最早一条早于录音保留功能，显示无录音标签](docs/images/history-console.png)

![展开的演示记录：波形、进度条、最终文本，以及重新识别 / 纠错 / 删除操作](docs/images/history-console-playing.png)

内嵌控制台可离线使用。按键、模式选择、实时波形和上一次会话的数据组成常驻顶栏。主题跟随系统，也可以在侧栏固定。

- **总览**。查看每日听写与手动打字、近两周对比、连续天数、语音图表、识别后端占比，并复制最近的听写。
- **实时**：识别中的文字实时滚动、开始/停止/取消、已加载的引擎与显存、实时日志。
- **识别引擎**：主引擎与备用引擎、整段转写引擎、本地模型与设备、快速预览、豆包/云端密钥（只写不读）、模型安装与进度。
- **词库**。全局、模式和项目范围的热词、替换与正则。导入 JSON 前查看重复和冲突，也可导出当前范围，或从历史纠错时选定范围。
- **模式与提示词**。管理自定义模式、步骤顺序、目标规则、样本预览和整理提示词。
- **快捷键与上屏**：录制按住说话的按键、按住阈值、上屏方式、预编辑、暂停媒体与提示音，以及“测试上屏”。
- **历史**：按天分组、波形回放；删除；用当前引擎重新识别某条录音；改正识别结果并一键加入替换规则或热词。
- **诊断**：`doctor` 检查、GPU、日志，以及用当前引擎回放你保存的录音做基准测试（实时率与相对原转写的字差异率）。

安全：只监听回环地址，拒绝非回环的 `Host`（防 DNS 重绑定），每个 API 请求都要带页面内嵌的本次启动令牌（其他网站读不到），拒绝跨站写入，永不返回 API 密钥。设置写回 `config.toml` 时保留原有注释。接口见 `docs/console-api.md`。

## 模型目录

| ID | 版本与字节数 | 固定源与 SRI SHA-256 |
| --- | --- | --- |
| `streaming-paraformer-bilingual-zh-en` | `asr-models-2024-03-10`；`1047319737` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-streaming-paraformer-bilingual-zh-en.tar.bz2><br>`sha256-VGKh/OQmk96uVyrx6MRocSSxKqhf5h/00xaLtSgOIF8=` |
| `qwen3-asr-1.7b-gguf` | `Q8_0`; `2185030624` | <https://huggingface.co/handy-computer/Qwen3-ASR-1.7B-gguf/resolve/main/Qwen3-ASR-1.7B-Q8_0.gguf><br>`sha256-mg2BeS3+otXyeLimPes+puAhOc5CwjAfMuoZxPd1Jrc=` |
| `qwen3-asr-0.6b-gguf` | `Q8_0`; `850423456` | <https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf/resolve/main/Qwen3-ASR-0.6B-Q8_0.gguf><br>`sha256-8IGy1eI71mnZLMMx1yKooGgZQ7jm80tImW/Vwxm1rNg=` |
| `qwen3-asr-0.6b-int8` | `asr-models-2026-03-25`; `878702423` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2><br>`sha256-OT+KFOL1+5Z0aqqzQpl6QGQQAfvVv5WSoICoMpF47pY=` |
| `sense-voice-int8` | `asr-models-2025-09-09`; `165783878` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2><br>`sha256-cwX3kFv893+gs5OIoxPz2jXGjZcWYaZUdbVvshYsjmM=` |
| `silero-vad` | `asr-models`; `643854` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx><br>`sha256-niRJ4Qh0ltjUyrqQfyPgvT942R+lUkebucI6wJy7H9Y=` |
| `gtcrn` | `speech-enhancement-models`，535,638 字节 | [Sherpa-ONNX GTCRN 模型](https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx) `sha256-53YDrAwj2sMifdLXE1s6WFy+4meQSK7PqIZlfTrhtTQ=` |

安装时经 HTTPS 校验 SRI 哈希与字节数，按白名单检查归档成员，并写入按文件哈希的 manifest。`current` 符号链接指向 `versions/<id>/<version>-<digest12>`，原子激活模型。托管模型在加载时校验。如果常驻进程已加载模型，激活替换版本后需要重新加载引擎或重启进程。`voiceless model list --json` 在 `license_status` 字段报告许可证状态，再分发前请独立核验许可证。

讲话较轻或离麦克风较远时，可运行 `voiceless model install gtcrn`，再为
`local-offline` 设置 `[local] denoise = true`。控制台的识别引擎页也有「远讲降噪」开关。
语音增强在检测和转写之前运行，历史录音保存的是麦克风原声。
实测条件和数据见[语音链路调研](docs/wechat-voice-research.md)。

Qwen ONNX 和 GGUF 主模型都可启用快速预览。运行 `voiceless model install sense-voice-int8`，
设置 `[local] fast_preview = true`，再重新加载识别引擎。SenseVoice 在 CPU 上生成实时预览，
已结束的语音段由所选 Qwen 模型定稿。预览文字可能与最终结果不同。标准 `voiceless-cpu`
软件包可用 `qwen3-asr-0.6b-int8` 启用此设置。

在 x86-64 Linux 上，可以用 Bun 安装，也可以在检出的项目目录运行
`nix run .#voiceless-vulkan -- doctor`。两个构建都能使用系统 Vulkan 驱动。
安装 `silero-vad` 和一个 Qwen GGUF 模型后，把 `[asr] streaming_backend` 设为 `"local-offline"`。
两个构建的 `[local] provider` 都默认是 `auto`。它会选用可用 GPU，否则用 CPU。
设为 `"vulkan"` 可强制要求 Vulkan 设备。

支持 x86-64-v3 的机器可用 `nix run .#voiceless-cpu-avx2 -- doctor` 检查带 AVX2 GGUF 引擎的包，
该包默认使用 CPU。
想缩短定稿等待，可把 `[local] model` 设为 `"qwen3-asr-0.6b-gguf"`。
真实中文回放中，0.6B 定稿更快，字错率也更高。
[模型实测对照](docs/wechat-voice-research.md#qwen-final-model-size-on-real-recordings)

Home Manager 可设置 `programs.voiceless.package = inputs.voiceless.packages.${pkgs.system}.voiceless-vulkan`
启用 Vulkan。也可在同一设置中选择 CPU GGUF 包 `voiceless-cpu-avx2` 或标准 CPU 包 `voiceless-cpu`。

## 从 type4me-linux 迁移

Voiceless 只使用 `voiceless` 命名的 XDG 目录，不读取、移动、删除旧 `type4me-linux` 目录。手动迁移：

1. 配置。把 `~/.config/type4me-linux/config.toml` 的 `[cloud]` 段复制到新文件；把 `streaming_backend` 改为 `cloud-realtime` 或 `local-streaming`（旧值已删除）。
2. 模型。运行 `voiceless model install streaming-paraformer-bilingual-zh-en`。目录独立，Voiceless 不复用旧文件。
3. 历史。Voiceless 不导入旧 SQLite 历史；需要时用旧工具导出 CSV。

回滚：重新安装旧版 `type4me-linux`。两个应用互不触碰对方状态。

## 设计

单二进制、分层边界。`coordinator::run_session` 是实时会话唯一的编排边界。每个环境（采集、传输、注入器、处理器、历史、事件槽）都是 trait；CLI 与 daemon 共享一条管道；测试用 fake 替换任意一边。

```mermaid
flowchart TB
    main[main.rs CLI / 退出码] --> cmd[命令层：stream、batch、model、mode、history、daemon]
    cmd --> coord[coordinator.rs — 唯一副作用边界]
    coord --> cap[capture.rs — pw-record + WavRecorder]
    coord --> rt[realtime.rs — DashScope WebSocket]
    coord --> lasr[local_asr.rs — Sherpa-ONNX 在线]
    coord --> sess[session.rs — 转写状态机]
    cmd --> hist[history.rs — SQLite schema v2]
    cmd --> web[console/ — 回环 axum 控制台（daemon 内）]
    cmd --> models[models.rs — 固定供应链]
    web --> hist
```

设计决策：

1. **有界无损音频流。** chunk 进入 16 槽 ×32 ms 队列。队列满或单块发送超 500 ms deadline 时会话失败。Voiceless 不丢块、不重排。
2. **连接先于采集。** ready 门在 `pw-record` 启动前运行。鉴权与连接失败不产生音频。
3. **固定停止次序、一次注入。** 停止新块 → 停采集 → 冲刷尾帧 → FIFO drain → 恰好一次 `finish` → 读最终事件 → 至多注入一次。取消路径不注入部分文本。
4. **录音是装饰器。** `WavRecorder` 包装 `AudioCapture`，把 chunk 镜像进 `.partial` 文件。只有成功会话 finalize WAV。镜像失败只禁用保存，不影响识别、注入、历史。cancel 与 drop 删除临时文件。音频行与文件同生同死。
5. **控制源参数化。** `stream::run_with_control` 接收命令 channel。CLI 映射 SIGINT/SIGTERM（第一次停止、第二次取消）；daemon 映射热键 Activate/Cancel，gateway 状态机保证同一时刻至多一个会话。
6. **私有 XDG 持久化。** 密钥配置和 WAL SQLite 历史使用 0600 权限。录音在 `data/audio/`。托管模型原子激活，在加载时校验。用户数据保存在 Nix store 之外。
7. **内嵌控制台。** `console/` 是 daemon 内的 axum 服务：仅监听回环、校验 `Host`、每次启动生成令牌、拒绝跨站写入、密钥只写不读。前端经 `include_str!` 内嵌。音频 URL 只含 record id，文件路径从数据库行读取。
8. **严格配置契约。** 未知键报错；已移除的旧值被拒绝，Voiceless 不静默改写。

完整运行时、持久化与集成契约见 [`docs/architecture.zh.md`](docs/architecture.zh.md)，含会话生命周期图与实测质量门禁。

## 开发

```bash
just test    # nix develop -c cargo test --all-targets
just lint    # cargo fmt --check + clippy -D warnings
just check   # lint + test + nix flake check -L
just run …   # nix run . -- …
just bridge-test  # 在私有 D-Bus 会话里跑 Fcitx5 桥接端到端测试
just ui-test  # voiceless-ui/ 的 GPUI 端到端测试（独立的 crate 与开发 shell）
just visual-check  # 自动检查 GPUI、网页、Tauri 和 Eww，生成 HTML 截图报告
```

GPUI 原生客户端和网页控制台都提供五套配色，支持浅色和深色模式。两个客户端分别保存外观选择。详见[桌面外观与截图验收](docs/desktop-client.md)。

真实质量门禁为 `benchmark asr`（CER ≤ 0.02）；真实延迟门禁为 `benchmark latency`（stop→inject p99 ≤ 1.0 s）。两者见 `docs/low-latency-rust-plan.md` 与 OpenSpec change。缺真实凭据或 Wayland 注入环境时报告 skip，不报告通过。

文档：

- [`CONTRIBUTING.zh.md`](CONTRIBUTING.zh.md)：开发 shell、`just` 配方、已知构建坑、没有麦克风怎么跑会话、如何添加后端 / 模型 / 配置键 / 控制台端点。
- [`docs/architecture.zh.md`](docs/architecture.zh.md)：进程模型、会话不变量、后端、注入、daemon、控制台、持久化、打包。
- [`docs/console-api.md`](docs/console-api.md)：控制台全部 HTTP 端点及其安全规则。
- [`docs/desktop-client.md`](docs/desktop-client.md)（英文）：原生 GPUI 桌面客户端（`voiceless-ui/`）的命令行、数据来源与 vendored 的 Blade 补丁。
- [`CHANGELOG.md`](CHANGELOG.md) 与 [`SECURITY.md`](SECURITY.md)。
- 代码：每个 Rust 模块以 `//!` 注释开头；`cargo doc --no-deps --document-private-items` 可渲染整个 crate。
- 历史：`openspec/changes/migrate-voiceless-native-streaming/`（Rust 切换规格）与 `docs/low-latency-rust-plan.md`（促成它的方案）。

## 相关

- PipeWire：<https://pipewire.org/>
- Sherpa-ONNX：<https://github.com/k2-fsa/sherpa-onnx>
- XDG Desktop Portal：<https://flatpak.github.io/xdg-desktop-portal/>
