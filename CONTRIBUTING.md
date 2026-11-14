# 参与 ArcRecall

[English](./CONTRIBUTING.en.md) | 中文

感谢你帮助改进 ArcRecall。Issue 和 Pull Request 均可使用中文或英文。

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

## 提交 Pull Request

- 每个 Pull Request 只处理一个明确问题。
- 如果已有相关 Issue，请在说明中关联。
- 同时说明改动原因和改动后的行为。
- 桌面端的可见界面改动需要附截图。
- 安装方式、命令或行为发生变化时，请同步更新文档。
- 避免夹带无关的格式化、生成文件或依赖更新。

## 项目结构

- `src/`：Next.js 界面。
- `src-tauri/`：Tauri 桌面适配层。
- `crates/arc-recall-core/`：Rust 核心逻辑。

环境配置、启动与打包方式见 [README](./README.md#本地开发)。

## 验证

请运行与本次改动相关的检查，并在 Pull Request 中记录命令和结果。未修改的应用不需要勾选对应检查项。

```powershell
pnpm lint
pnpm typecheck
pnpm test
cargo test --workspace --all-targets --all-features
```

测试应保护可观察的行为和真实回归风险：

- 保留数据持久化、凭据保护、并发与取消、失败回退和发布完整性测试。
- 同一执行路径已有更完整的测试时，合并独有断言，删除重复用例。
- 简单赋值、固定展示文案和路径拼接不必逐一测试；兼容性、输入边界和安全约束仍需覆盖。
- 使用可重复的夹具和临时目录，不把依赖本机私人归档或历史数据库的诊断探针作为回归测试。
- `pnpm test:ui` 验证渲染与交互；模拟 IPC 的浏览器测试不能替代 `pnpm test:desktop` 的原生集成验证。
- `pnpm test:desktop:compression` 在真实 Tauri/WebView2 中验证压缩预设、历史重试、密码重新确认、输出冲突保留、备份恢复和重启持久化。
- `pnpm test:desktop:archive-extensions` 在隔离数据目录及专用测试注册表键中验证首次推荐设置、右键菜单开关、第二实例交接、分卷与补卷、空间预检、嵌套结果树和压缩队列重启恢复。
- `pnpm test:desktop:batch-compression` 验证分别打包、顺序调整、缺失来源失败后继续、失败项重试、自动校验及独立复查输出。
- Windows CI 也运行 `test:desktop:checkpoints`、`test:desktop:additional-formats`、`test:desktop:background-settings`、`test:desktop:duplicates` 和 `test:desktop:preview-index`，分别覆盖断点重启、新格式、后台偏好、重复归档与完整目录索引。可用 `pnpm` 单独执行对应脚本。

执行 `pnpm install` 会启用提交前钩子。每次提交前，
钩子都会执行 Oxfmt 和 `cargo fmt` 格式检查；如果检查失败，请先运行：

```powershell
pnpm format
cargo fmt --all
```

项目目前不强制提交信息格式。

## 本机发布环境

`pnpm release` 和 `pnpm package` 在子 PowerShell 中准备编译环境。针对 Intel 13/14 代 K 系列的混合架构 CPU，默认尝试按系统拓扑选择当前进程可用的能效核心，并在未指定 `CARGO_BUILD_JOBS` 时设为 4。这个措施曾解决本机发布时跨依赖出现的编译器访问异常，不代表已经确认硬件故障。它只影响本次进程及子进程，不修改 BIOS、系统电源配置或父终端。其他 CPU 保留原设置；探测失败会提示并回退。

可通过 `ARC_RELEASE_CPU=default` 禁用选择，或用 `ARC_RELEASE_CPU=efficiency` 强制选择能效核心（不可用时停止）。直接调用 `pnpm release:local` 不经过 PowerShell 环境准备；推荐使用 `pnpm release`。

GitHub 附件上传前会以最多 12 秒的无凭据请求探测 `uploads.github.com` 直连。可用时仅为上传子进程追加该域名到 `NO_PROXY`，保留原有例外和其他 API 的代理配置；不可用则沿用原网络配置。`ARC_RELEASE_UPLOAD_ROUTE` 支持 `auto`（默认）、`direct`（探测失败即停止）和 `proxy`（完全沿用现有配置，不额外探测）。探测成功只代表连接可用，不保证大文件吞吐量。

每次附件上传默认最多等待 600 秒；可设置 `ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS` 为 60–7200 秒。上传失败或超时会保留本地产物及草稿，不自动覆盖同名附件，也不会正式发布。按输出中的产物目录核对草稿后，可用 `gh release upload` 补传缺失附件；正式发布前仍需核验五个附件的大小、SHA-256 和更新清单。避免直接重跑构建命令或用 `--clobber` 覆盖未经核对的附件。

```powershell
$env:ARC_RELEASE_CPU = 'efficiency'
$env:ARC_RELEASE_UPLOAD_ROUTE = 'direct'
$env:ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS = '1200'
pnpm release
```

## 许可证

提交贡献即表示你同意相关内容按照 [Apache License 2.0](./LICENSE) 授权。
