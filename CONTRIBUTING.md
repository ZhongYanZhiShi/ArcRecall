# 参与 ArcRecall

[English](./CONTRIBUTING.en.md) | 中文

感谢你帮助改进 ArcRecall。Issue 和 Pull Request 均可使用中文或英文。

[开始之前](#开始之前) · [报告问题](#报告问题) · [提议功能](#提议功能) · [本地开发](#本地开发) · [验证](#验证) · [提交 Pull Request](#提交-pull-request) · [Windows 构建](#windows-构建) · [许可证](#许可证)

## 开始之前

- 新建 Issue 或 Pull Request 前，请先搜索是否已有相同内容。
- 较大的功能或涉及项目结构的改动，建议先通过 Issue 讨论。
- 示例和日志中不要包含密码、私人文件名、压缩包内容或其他敏感信息。

## 报告问题

请使用 Bug 模板，并尽量提供：

- 清晰的复现步骤
- 预期行为与实际结果
- 受影响的应用和运行环境
- 可以安全公开的最小示例或脱敏日志

## 提议功能

请先说明使用场景，再描述期望的实现方式。内容应包括当前遇到的困难、期望结果，以及考虑过的其他方案。

## 本地开发

需要稳定版 Rust、Node.js 22.12+（22.x）或 24+、pnpm 10+、mise，以及 [Tauri 平台依赖](https://v2.tauri.app/start/prerequisites/)。固定工具版本见 [mise.toml](./mise.toml)。

```powershell
git clone https://github.com/ZhongYanZhiShi/ArcRecall.git
cd ArcRecall
mise install
pnpm install
pnpm dev
```

`pnpm dev` 会启动桌面客户端。浏览器预览使用 `pnpm dev:web`，仅用于界面开发，文件处理需使用桌面版。

### 项目结构

- `src/`：Next.js 界面。
- `src-tauri/`：Tauri 桌面适配层。
- `crates/arc-recall-core/`：Rust 核心逻辑。

## 验证

请运行与本次改动相关的检查，并在 Pull Request 中记录命令和结果。

```powershell
pnpm lint
pnpm typecheck
pnpm test
cargo test --workspace --all-targets --all-features
```

### 界面测试

首次运行前执行 `pnpm exec playwright install chromium`，再用 `pnpm test:ui` 检查渲染与交互。浏览器测试模拟 IPC，桌面集成需另行验证。

### 桌面测试

原生测试需要 Windows、WebView2 和 7-Zip。按 [Windows CI](./.github/workflows/ci.yml) 的方式，在项目根目录构建独立的调试程序，再运行相关测试。

```powershell
$env:CARGO_TARGET_DIR = Join-Path (Get-Location) "target/native-e2e"
pnpm exec tauri build --debug --no-bundle
pnpm test:desktop
```

建议使用单独的 PowerShell 会话，避免 `CARGO_TARGET_DIR` 影响后续构建。测试默认读取 `target/native-e2e/debug/arc-recall-desktop.exe` 和 `C:/Program Files/7-Zip/7z.exe`。路径不同时，分别设置 `ARC_RECALL_TEST_BINARY` 和 `ARC_RECALL_TEST_7ZIP`。

| 测试范围                                             | 命令                                               |
| ---------------------------------------------------- | -------------------------------------------------- |
| 压缩预设、重试、密码确认、输出冲突和备份恢复         | `pnpm test:desktop:compression`                    |
| 分别压缩、队列排序、失败重试和校验                   | `pnpm test:desktop:batch-compression`              |
| 首次设置、右键菜单、分卷、空间预检、结果树和队列恢复 | `pnpm test:desktop:archive-extensions`             |
| 重启后继续恢复                                       | `pnpm test:desktop:checkpoints`                    |
| 扩展格式                                             | `pnpm test:desktop:additional-formats`             |
| 后台任务偏好                                         | `pnpm test:desktop:background-settings`            |
| 重复归档                                             | `pnpm test:desktop:duplicates`                     |
| 完整目录索引                                         | `pnpm test:desktop:preview-index`                  |
| 系统托盘与历史结果树                                 | `node scripts/desktop-smoke.mjs --background-only` |

### 测试设计

测试应保护可观察的行为和真实回归风险：

- 保留数据持久化、凭据保护、并发与取消、失败回退和发布完整性测试。
- 同一执行路径已有更完整的测试时，合并独有断言，删除重复用例。
- 简单赋值、固定展示文案和路径拼接不必逐一测试；兼容性、输入边界和安全约束仍需覆盖。
- 使用可重复的夹具和临时目录，不把依赖本机私人归档或历史数据库的诊断探针作为回归测试。
- 用例名称描述场景或预期行为。使用通用文件名，保留触发问题所需的中文、空格、方括号或伪装后缀。

## 提交 Pull Request

- 每个 Pull Request 只处理一个明确问题。
- 如果已有相关 Issue，请在说明中关联。
- 同时说明改动原因和改动后的行为。
- 桌面端的可见界面改动需要附截图。
- 安装方式、命令或行为发生变化时，请同步更新文档。
- 避免夹带无关的格式化、生成文件或依赖更新。

### 提交前检查

执行 `pnpm install` 会启用提交前钩子。每次提交前，钩子都会执行 Oxfmt 和 `cargo fmt` 格式检查；如果检查失败，请先运行：

```powershell
pnpm format
cargo fmt --all
```

项目目前不强制提交信息格式。

## Windows 构建

- `pnpm desktop:build` 构建附带离线资源的完整版。
- `pnpm desktop:build:basic` 构建基础版。

本地签名打包、版本发布和故障排查见[维护者发布指南](./docs/releasing.md)。

## 许可证

提交贡献即表示你同意相关内容按照 [Apache License 2.0](./LICENSE) 授权。
