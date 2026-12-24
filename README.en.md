English | [简体中文](./README.md)

# ArcRecall

ArcRecall is a Windows desktop app that identifies archives by their contents, creates copies with the correct extension while preserving the originals, and extracts nested archives locally. It can also create encrypted or split 7z and ZIP archives.

[Download for Windows x64](https://github.com/ZhongYanZhiShi/ArcRecall/releases) · [User guide](./docs/user-guide.en.md) · [Contributing](./CONTRIBUTING.en.md)

## Installation

**Choose Full for a first install.** Both editions have the same features. There are no verified macOS or Linux packages yet.

| Edition | Filename                                | When to use                                                                                                     |
| ------- | --------------------------------------- | --------------------------------------------------------------------------------------------------------------- |
| Full    | `ArcRecall_VERSION_x64-full-setup.exe`  | Includes offline engine resources; recommended for first installation, offline use, or restoring resources      |
| Basic   | `ArcRecall_VERSION_x64-basic-setup.exe` | Excludes offline engine resources; upgrade an existing full installation or use engines you configured yourself |

Install over the existing version to keep engines, offline resources, settings, dictionaries, and history. In-app updates use Basic. To refresh offline resources, install Full for the same version and deploy the engines.

## Quick start

1. Open **Settings → Extraction and decryption → Engine management → Full engine bundle**. If deployment is pending, deploy the bundled resources offline. On the extraction page, choose **CPU only** if no compatible GPU is available.
2. Drop the archive into the extraction page. For a split archive, keep all volumes together in one folder.
3. Enter the password if you know it. Otherwise, you can add or import candidates on the **Dictionary** page.
4. Start recovery and extraction. Open the output folder or review the result tree to retry unfinished archives.

Recovery tries known passwords, local password history, and dictionary candidates. Success depends on finding a match. ArcRecall does not support brute force and has no plans to add it.

## Common tasks

| Goal                                                       | Guide                                                                                                                   |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| Find disguised archives or missing volumes                 | [Scanning and volumes](./docs/user-guide.en.md#scanning-and-volumes)                                                    |
| Search paths and extract selected files                    | [Preview and selective extraction](./docs/user-guide.en.md#preview-and-selective-extraction)                            |
| Identify duplicates or test archives before extraction     | [Duplicates and integrity checks](./docs/user-guide.en.md#duplicates-and-integrity-checks)                              |
| Check disk space or preserve the original folder structure | [Extraction and folder cleanup](./docs/user-guide.en.md#extraction-and-folder-cleanup)                                  |
| Resume an interrupted password search                      | [Dictionaries and checkpoints](./docs/user-guide.en.md#dictionaries-and-checkpoints)                                    |
| Reuse extraction settings or pause a batch                 | [Processing presets and queues](./docs/user-guide.en.md#processing-presets-and-queues)                                  |
| Compress sources separately, split output, or verify it    | [Compression and verification](./docs/user-guide.en.md#compression-and-verification)                                    |
| Export reports or schedule backups                         | [Task records](./docs/user-guide.en.md#task-records) · [Backup and restore](./docs/user-guide.en.md#backup-and-restore) |
| Configure Explorer integration or background processing    | [Desktop and background tasks](./docs/user-guide.en.md#desktop-and-background-tasks)                                    |

## Supported formats

| Format          | Volume support and limits                                                                             |
| --------------- | ----------------------------------------------------------------------------------------------------- |
| 7z              | Supports contiguous numbered volumes                                                                  |
| ZIP / ZIP64     | Supports `.z01 … .zip` and `.zip.001 …` volumes                                                       |
| RAR3 / RAR5     | Supports `.partN.rar` and legacy `.rar / .r00 …` sets; encryption variants depend on engine support   |
| TAR / GZIP / XZ | Content detection despite misleading extensions and nested extraction; no encryption in these formats |
| LZ4 Frame       | Only unwraps supported inner archives                                                                 |

Split archives require a complete volume set. Creating numbered split archives is supported. Password recovery is not guaranteed; GPU recovery requires a usable Hashcat device.

## Contributing

[Issues](https://github.com/ZhongYanZhiShi/ArcRecall/issues) and pull requests are welcome. See the [contributing guide](./CONTRIBUTING.en.md#local-development) for setup, builds, and testing.

## License

Licensed under [Apache License 2.0](./LICENSE). Only process files you own or are authorized to access.
