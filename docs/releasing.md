[贡献指南](../CONTRIBUTING.md) · [English](./releasing.en.md)

# ArcRecall 维护者发布指南

在 Windows x64 上按[本地开发](../CONTRIBUTING.md#本地开发)配置环境，然后在项目根目录打开 PowerShell。

> 只需生成签名安装包时，运行 `pnpm package`。`pnpm release` 即使只创建草稿，也会在全部测试和两版安装包校验通过后推送提交和标签。

## 准备签名密钥

脚本默认读取 `~/.tauri/arc-recall.key` 和对应的 `.pub` 文件，缺失时会提示选择已有密钥。也可通过 `TAURI_SIGNING_PRIVATE_KEY` 指定私钥路径，通过 `TAURI_UPDATER_PUBLIC_KEY` 提供公钥文件的完整内容。按提示输入密码，切勿将私钥或密码写入仓库。

普通 Windows x64 构建使用 `src-tauri/tauri.conf.json` 中的 `plugins.updater.pubkey` 校验正式更新。发布时应使用与该公钥配对的私钥。更换签名密钥前需安排旧客户端的迁移，否则已安装的版本无法验证新安装包。

## 本地签名打包

`pnpm package` 需要干净的 Git 工作区和已有的更新签名密钥。它读取 `package.json` 中的当前版本，仅在本地生成文件。

打包后，脚本向 `artifacts/package-v版本号-*` 输出两版安装包、对应的 `.sig` 文件和指向基础版的 `latest.json`。

## 编写发布说明

发布说明面向普通用户，统一使用简体中文。要保留下方的 Markdown 标题和分节，请提前写入 `.github/release-notes/vX.Y.Z.md`，文件名与 Git 标签一致。启动向导前先提交该文件，确保工作区干净。若文件不存在，向导会将每个非空输入行作为一个列表项，单独输入 `.` 结束。

### 内容结构

按以下顺序组织，可参考 [v0.4.0 的正文](../.github/release-notes/v0.4.0.md)。

1. 标题使用 `# ArcRecall vX.Y.Z`。
2. 注明发布日期、正式版或预发布版、支持平台。
3. 用一两句话概括这次更新对用户的主要价值。
4. 按「新增」「优化」「修复」列出相对上一版的变化，省略空分类。首次发布可用「核心功能」介绍主要能力。
5. 如有不兼容变更、数据迁移或必须手动完成的步骤，在「安装与升级」中突出说明，放在固定页脚之前。

### 写作与核对

- 每条写清变化及其影响，保留必要术语，省略原始提交信息和无关实现细节。不另设「已知限制」「使用与反馈」或「相关链接」章节。
- 发布前删除占位文字，对照目标版本、实际产物和验证结果核实日期、安装包名称、下载链接和测试结论。
- 用户只需下载安装包。`.sig` 和 `latest.json` 供应用更新使用，无需手动下载。

### 安装包选择页脚

新版本由 `pnpm release` 自动追加[公共安装模板](../.github/release-notes/installation.md)。模板依次包含一句选择建议、Basic 与 Full 的三列对比表、共用升级与部署说明，不写版本号、文件大小或下载地址。

向导只会跳过与当前模板完全一致的页脚。从旧版复制正文时，请删去旧的「安装包选择」段落，以免重复。重试已提交的版本时，向导保留原说明。

## 发布到 GitHub

在 Windows x64 上用 GitHub CLI 登录维护者账号。准备好 WebView2、PowerShell 7（`pwsh`）、7-Zip 和已有签名密钥。切换到 `main` 并提交源码及暂存区改动。若只有 `assets/` 下的未跟踪素材，向导会从提交创建独立工作树，原素材不会被提交或打包。

运行 `pnpm release`，核对版本号、[发布说明](#编写发布说明)和发布方式。确认后按以下顺序执行。

1. 仅在本地提交版本文件和发布说明。
2. 按锁文件安装依赖，执行格式检查、静态检查、类型检查、前端和 Rust 测试、浏览器测试及全部 `test:desktop` 系列测试。升级验收使用临时密钥和独立安装目录。Rust 测试默认使用两个线程，可用 `RUST_TEST_THREADS` 指定。Cargo 沿用项目的 `#[ignore]` 标记，依赖额外引擎或 GPU 环境的专项测试不计入常规发布检查。
3. 生成 Basic、Full 两版安装包及签名，用应用内置公钥验签并生成指向 Basic 的 `latest.json`。再次确认源码和提交未变后，原子推送 `main` 和本次版本标签。即使本机开启了 `push.followTags`，也不会附带其他标签。
4. 按 GitHub 返回的草稿 ID 上传两版安装包和签名，最后上传清单。逐项核实上传状态、大小和 SHA-256。默认保留草稿，只有指定 `--publish` 才会在全部五项校验通过后发布并回读结果。预发布版本不会标记为 Latest。

## 故障排查

### 编译时缺少 msvcrt.lib

Windows 本地编译若自动选中的 Visual Studio 缺少 `msvcrt.lib`，可使用项目脚本选择完整工具链（仅影响当前 PowerShell 会话）：

```powershell
. ./scripts/prepare-release-environment.ps1
Initialize-ReleaseEnvironment
cargo check -p arc-recall-desktop
```

### 处理器选择

`pnpm release` 和 `pnpm package` 在子 PowerShell 中准备编译环境。针对 Intel 13/14 代 K 系列的混合架构 CPU，默认尝试按系统拓扑选择当前进程可用的能效核心，并在未指定 `CARGO_BUILD_JOBS` 时设为 4。这个措施曾解决本机发布时跨依赖出现的编译器访问异常，不代表已经确认硬件故障。它只影响本次进程及子进程，不修改 BIOS、系统电源配置或父终端。其他 CPU 保留原设置；探测失败会提示并回退。

可通过 `ARC_RELEASE_CPU=default` 禁用选择，或用 `ARC_RELEASE_CPU=efficiency` 强制选择能效核心（不可用时停止）。直接调用 `pnpm release:local` 不经过 PowerShell 环境准备；推荐使用 `pnpm release`。

### GitHub 附件上传

GitHub 附件上传前会以最多 12 秒的无凭据请求探测 `uploads.github.com` 直连。可用时仅为上传子进程追加该域名到 `NO_PROXY`，保留原有例外和其他 API 的代理配置；不可用则沿用原网络配置。`ARC_RELEASE_UPLOAD_ROUTE` 支持 `auto`（默认）、`direct`（探测失败即停止）和 `proxy`（完全沿用现有配置，不额外探测）。探测成功只代表连接可用，不保证大文件吞吐量。

每个附件默认超时 600 秒，可用 `ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS` 调整为 60–7200 秒。草稿或附件暂时不可见时，向导会分别等待 1、2、4、8、15 秒后重查。若创建响应丢失或缺少 ID，会按标签找回草稿。

上传中断后先查询远端，已匹配的附件直接跳过，缺失的附件最多尝试上传三次。若本次上传收到 HTTP 502，向导只清理同一草稿中同名、零字节且没有摘要的 `starter` 占位附件，再重试该文件。无法确认完整性时保留草稿和本地产物。

以下示例要求能效核心和直连均可用，并将单个附件的超时设为 20 分钟。

```powershell
$env:ARC_RELEASE_CPU = 'efficiency'
$env:ARC_RELEASE_UPLOAD_ROUTE = 'direct'
$env:ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS = '1200'
pnpm release
```

### 恢复中断的发布

将下方的 `vX.Y.Z` 换成原版本号。只希望保留草稿时，去掉 `--publish`。

```powershell
pnpm release --tag vX.Y.Z --publish
```

- **测试或打包失败**时保留本地版本提交，尚未推送新标签。修复并提交改动后重跑原版本，会重新测试和打包，不重复升版。
- **推送后上传中断**时保留 `artifacts/release-vX.Y.Z-*` 和 `artifacts/resume-vX.Y.Z-<提交>.json`。重跑后核对原提交、标签、草稿 ID、产物摘要和签名，复用通过检查的文件。已上传完毕的草稿也可用上面的命令继续发布。
- **发现冲突**时停止。请核对提交、草稿和同名附件，避免强制移动已推送标签或覆盖未知文件。已公开版本不会被修改。

临时工作树清理后，浏览器和桌面测试记录分别保留在原项目的 `test-results/release-ui/` 和 `test-results/test-desktop*/`。重试可复用 `target/local-release/` 与 `src-tauri/target/native-e2e/` 的编译缓存。
