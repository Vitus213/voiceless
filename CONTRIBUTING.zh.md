# 参与 Voiceless 开发

感谢你的参与。本页说明开发环境、改动必须通过的检查、代码布局，以及几个
不知道就会浪费时间的坑。英文版见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 开发环境

一切通过仓库根目录的 Nix flake 运行；Rust crate 本身在 `rust/`。

```bash
nix develop            # x86-64 上提供 CUDA 和 Vulkan SDK，供全特性 lint 使用
nix develop .#cpu      # 纯 CPU shell：CI 用的就是它，不下载 CUDA
nix develop .#vulkan   # x86-64 上的 Vulkan SDK，无需 CUDA 工具链
nix develop .#ui       # 仅 voiceless-ui/：原生 GPUI 桌面客户端
```

各个 shell 都导出 `SHERPA_ONNX_LIB_DIR` 和 `LD_LIBRARY_PATH` 以使用 nixpkgs 的 Sherpa-ONNX。
GPU 开发 shell 也会为 `cargo build --features cuda` 或 `cargo build --features vulkan`
设置 `TRANSCRIBE_CMAKE_ARGS`。

Nix 开发 shell 和软件包会嵌入 `frontend/` 经 Vite 构建的 HTML、JavaScript 和 CSS。
修改前端后，可在 `nix develop .#cpu` 中从仓库根目录构建并验收。

```bash
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
VOICELESS_CONSOLE_DIST="$PWD/frontend/dist" cargo test --manifest-path rust/Cargo.toml --test console
npm --prefix frontend exec -- playwright install chromium
npm --prefix frontend run test:e2e -- --grep navigation
```

可用 `VOICELESS_BIN` 指定浏览器测试使用的已安装程序。在 Nix shell 外执行 Cargo 时，
默认从 `frontend/dist/` 读取资源。

`just` 封装了常用命令，并总是带上 `--manifest-path rust/Cargo.toml`：

| 配方 | 实际执行 |
| --- | --- |
| `just test` | 在 `nix develop` 内运行 `cargo test --all-targets` |
| `just lint` | `cargo fmt --check` 与 `cargo clippy --all-targets --all-features -D warnings` |
| `just check` | `just lint`、`just test`，再 `nix flake check -L`（沙箱内构建并测试 CPU 包，含 doctest） |
| `just run …` | `nix run . -- …` |
| `just bridge-test` | 在私有 D-Bus 会话里跑 Fcitx5 桥接端到端测试（`scripts/fcitx5-bridge-test.sh`） |
| `just ui` | 在 `nix develop .#ui` 内运行 `voiceless-ui/`；`just ui-tray` 从托盘启动 |
| `just ui-test` | 在 `nix develop .#ui` 内运行 `voiceless-ui/` 的 `cargo test` |

### 值得知道的坑

- **复用 Cargo 构建目录。** Nix shell 提供 Sherpa-ONNX 和 ONNX Runtime 的链接配置。
  `just test` 和 `just lint` 自动使用它。手动构建时可在 shell 的 `rust/` 目录运行
  `cargo build --config "$VOICELESS_CARGO_CONFIG"`，直接链接 Nix 提供的库。
- **用 shell 里的 `cargo`/`clippy`/`rustfmt`。** 用户 profile 里的 clippy 会拒绝
  shell 的 rustc 构建出的 crate（E0514）。
- **GPU 推理测试需要主机驱动。** Vulkan Nix 包会在沙箱里运行无需模型的测试。
  在沙箱外做 Vulkan 回放时，进入 `nix develop .#vulkan` 并给 Cargo 加上 `--features vulkan`。
- **真实服务测试是 skip 不是 pass。** 名为 `real_*` 的测试与 `benchmark` 门禁
  需要凭据、已安装模型或 Wayland 会话；缺少时报告 `skip`/`unverified`，
  绝不报告通过。

### 没有麦克风也能跑会话

采集层从 `PATH` 启动 `pw-record`，所以端到端运行可以用假程序喂 WAV。在 `PATH`
上放一个可执行的 `pw-record`，把 16 kHz 单声道 PCM16 原始数据写到 stdout，并在
收到 SIGINT 时退出（要显式装信号处理器：脚本里用 `&` 启动的 daemon 会继承
`SIG_IGN`）。测试 Nix 安装的包时要调用 `bin/.voiceless-wrapped`，因为 wrapper
会把真正的 pipewire 放到 `PATH` 前面。把 `XDG_DATA_HOME` 指向临时目录（里面放一个
指向真实模型的 `models` 符号链接），测试会话就不会进入你的历史。

## 代码布局

```text
rust/src/
  main.rs            clap CLI、退出码                      lib.rs            crate 文档与模块地图
  coordinator.rs     一次会话：采集 → 传输 → 文本 → 注入 → 历史（唯一的副作用边界）
  session.rs         转写状态机                            capture.rs        pw-record + WavRecorder
  stream.rs          `stream` 命令：配置 → 后端（含备用）→ coordinator；各种注入方式
  realtime.rs        DashScope 实时 WebSocket              doubao.rs         火山引擎流式协议
  local_asr.rs       Sherpa-ONNX 流式 Paraformer           offline_asr.rs    VAD 分段的离线解码器
  gguf_asr.rs        transcribe.cpp GGUF 引擎（feature）   engine.rs         daemon 常驻的热引擎
  daemon.rs          gateway 状态机、D-Bus、热键状态机、控制台启动
  ctl.rs             `voiceless ctl` D-Bus 客户端          hotkey.rs         evdev 按住说话监听
  fcitx5.rs          Fcitx5 桥接客户端 + 预编辑 sink        media.rs          MPRIS 暂停、起止提示音
  text.rs            `[text]` 清理                         processing.rs     LLM 模式（openai-compatible、ollama）
  modes.rs           模式仓库（modes.json）                history.rs        SQLite 历史，schema v2
  models.rs          固定模型目录 + 安装器                 config.rs         严格 TOML schema、0600 门禁
  batch.rs / batch_cmd.rs       `transcribe`、`record`     doctor.rs         依赖检查
  benchmark*.rs / latency*.rs   CER 与延迟门禁             console/          axum 控制台
  *_cmd.rs           model / mode / history 的薄 CLI 适配层
rust/tests/          集成测试；`common/mod.rs` 放各种 fake（采集、传输、注入器、历史）
frontend/            Vite 控制台源码与 Chromium 端到端测试
voiceless-ui/       原生 GPUI 桌面客户端：独立的 crate 与开发 shell
fcitx5-bridge/       C++ Fcitx5 插件，暴露 dev.voiceless.Fcitx5Bridge1
contrib/eww-overlay/ 由 `voiceless ctl watch` 驱动的 eww 浮层
nix/                 Home Manager 模块、Fcitx5 桥接包
docs/                架构、控制台 API、历史方案
openspec/            规格与变更提案
.agents/skills/     规划改动用的 OpenSpec 与 Wayfinder 技能
scripts/asr_benchmark/  `benchmark asr` 用的语料、TTS 生成与归一化
```

动会话路径之前先读 `docs/architecture.zh.md`，里面列出了测试强制的不变量
（有界队列、停止次序、一次注入、取消不注入）。

## 提交改动

1. **新工作先用 OpenSpec 规划。** 新增功能或较大重构，先在 `openspec/changes/`
   下建立 OpenSpec 变更（提案、设计、规格增量与任务），并用 `.agents/skills/`
   里的 Wayfinder 技能拆解，然后才写实现代码。
2. **保住契约。** CLI 名称与选项、TOML 键、JSON 事件字段、模型 ID 与 D-Bus
   名称都是稳定标识。删除或重命名需要在 `CHANGELOG.md` 和 README 表格里说明。
   未知 TOML 键与已移除的旧值是故意拒绝的，不要加静默改写。
3. **测试先行。** 先写出能复现问题或定义新行为的失败测试，再实现到通过，
   不跳过断言、不放宽断言。每个行为改动都在 `rust/tests/` 下用
   `tests/common/mod.rs` 的 fake 补集成测试；协议代码用抓到的帧补单元测试；
   `voiceless-ui/` 在自己的源码里补 `#[gpui::test]`（`just ui-test`），
   涉及界面的改动还要在真实桌面会话里目视确认。需要真实服务的测试必须
   干净地 skip。
4. **文档同一提交。** 用户可见的改动要同时更新 `README.md` 与 `README.zh.md`，
   控制台端点更新 `docs/console-api.md`，桌面客户端更新 `docs/desktop-client.md`，
   新模块或不变量更新 `docs/architecture.md` 与 `docs/architecture.zh.md`，
   并补 `CHANGELOG.md`。
5. **注释解释为什么。** 模块文档（`//!`）写明它在管道里的位置和保证；公开项
   写 `///`；超时、协议细节、规避手段写行内注释。doc 注释里不要放 Rust 代码块
   （`nix flake check` 会把它们当 doctest 编译）。
6. **提 PR 前跑 `just check`**，改到 `voiceless-ui/` 时再跑 `just ui-test`。
   CI 跑的是同样的 `cargo fmt --check`、`cargo test --all-targets`（CPU shell）
   与 `nix flake check`。

### 提交信息

Conventional-commit 风格，祈使语气，一次提交一个改动：`feat: …`、`fix: …`、
`docs: …`、`test: …`、`ci: …`、`chore: …`，可带作用域（`fix(ci): …`）。标题里
点名受影响的配置段或命令会更清楚（`feat: [text] cleanup — …`）。

### Pull request

说明行为改动、如何验证（跑了哪些测试；涉及注入或热键时在哪个桌面验证）以及
契约变化。控制台改动的截图放 PR 里，除非 README 要用，否则不放 `docs/images`。

## 如何添加

- **流式后端**：实现 `BackendTransport`（见 `coordinator.rs`），在
  `stream::open_transport` 加 `"<name>"` 分支，在 `config.rs` 加带校验的配置段，
  为缺凭据加 `StreamError` 变体，在 `rust/tests/` 补协议测试，并在 README 的
  「配置」与「适配」加行。ready 门必须在采集开始前失败。
- **模型**：在 `models::catalog()` 加 `ModelSpec`，固定 URL、字节数、SRI
  SHA-256、归档成员白名单与 `license_status`，再让
  `offline_asr::OfflineFamily::for_model`（或流式路径）知道怎么加载。提交前
  独立核验哈希。
- **控制台端点**：`console/` 里的 handler、`docs/console-api.md` 的一行、
  `tests/console.rs` 里覆盖令牌与 `Host` 检查的测试，以及
  `frontend/src/` 的页面代码。
- **配置键**：`config.rs` 里带默认值的字段、校验、两种语言的 README 键参考，
  以及用户需要编辑时的控制台设置页。

## 发布

把 `rust/Cargo.toml`、`rust/Cargo.lock` 的版本和 `CHANGELOG.md` 合入默认分支，再推送匹配的
`vX.Y.Z` 标签。[原生发布工作流](.github/workflows/native-release.yml)会验收两种 Linux 架构，
再发布 npm 平台包、主包和 GitHub Release。手动运行工作流用于生成候选包。
首次授权和部分发布后的重试说明见 [自动发版](docs/non-nix-distribution.md#自动发版)。

Nix 用户仍通过更新 `flake.lock` 中的 `voiceless` 输入并应用 Home Manager 或 NixOS 配置升级。
