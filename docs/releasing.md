[贡献指南](../CONTRIBUTING.md) · [English](./releasing.en.md)

# ArcRecall 维护者发布指南

在 Windows x64 上按[本地开发](../CONTRIBUTING.md#本地开发)配置环境，然后在项目根目录打开 PowerShell。

> 只需生成签名安装包时，运行 `pnpm package`。`pnpm release` 即使只创建草稿，也会在确认后推送提交和标签。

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

`pnpm release` 需要 Windows x64、干净的 `main` 分支、维护者 GitHub 登录和已有签名密钥。确认后，向导会提交版本文件、推送 `main` 和标签，执行检查并打包，默认上传到 GitHub 草稿。添加 `--publish` 会在五个附件校验通过后正式发布。

通过 GitHub CLI 登录维护者账号。运行向导时，核对版本号、[发布说明](#编写发布说明)和发布方式。预发布版本不会标记为 Latest。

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

每次附件上传默认最多等待 600 秒；可设置 `ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS` 为 60–7200 秒。上传失败或超时会保留本地产物及草稿，不自动覆盖同名附件，也不会正式发布。按输出中的产物目录核对草稿后，可用 `gh release upload` 补传缺失附件；正式发布前仍需核验五个附件的大小、SHA-256 和更新清单。避免直接重跑构建命令或用 `--clobber` 覆盖未经核对的附件。

以下示例要求能效核心和直连均可用，并将单个附件的超时设为 20 分钟。

```powershell
$env:ARC_RELEASE_CPU = 'efficiency'
$env:ARC_RELEASE_UPLOAD_ROUTE = 'direct'
$env:ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS = '1200'
pnpm release
```

### 恢复中断的发布

先检查已创建的提交、标签和草稿附件。修复问题并确认工作区干净后，如需继续向导，运行 `pnpm release --tag vX.Y.Z`，将示例标签换成原标签。若只缺附件，按上节补传即可。
