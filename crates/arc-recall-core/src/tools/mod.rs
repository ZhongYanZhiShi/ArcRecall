mod bundle;
mod compression;
mod duplicates;
pub use duplicates::{ArchiveDuplicateReport, check_archive_duplicates};
mod folder_scan;
mod hashcat;
mod install_io;
mod john;
mod preview;
mod seven_zip_listing;
pub mod volume_diagnostics;
pub use folder_scan::{FolderScanResult, scan_archive_folder};
mod recovery;
mod runner;
pub use preview::{
    ArchivePreview, ArchivePreviewIndex, ArchivePreviewQuery, preview_archive,
    preview_archive_with_limits,
};

pub use bundle::{
    ENGINE_BUNDLE_MANIFEST_VERSION, ENGINE_BUNDLE_TARGET, EngineBundleError, EngineComponentStatus,
    FullEngineBundleInstallResult, FullEngineBundleManager, FullEngineBundleStatus, JOHN_VERSION,
    PERL_VERSION, SEVEN_ZIP_VERSION,
};
pub use compression::{
    CompressionError, CompressionFormat, CompressionJob, CompressionPhase, CompressionResult,
    CompressionUpdate, PreparedCompressionJob, compress_archive, prepare_compression,
    resolve_available_archive_path, sanitize_archive_base_name,
};
pub use hashcat::{
    HASHCAT_GITHUB_REPO, HASHCAT_MANIFEST_VERSION, HashcatInstallResult, HashcatStatus,
    HashcatToolDownloader, HashcatToolError,
};
pub use john::{JohnPerlStatus, probe_john_perl};
pub use recovery::{
    ArchiveActionRequest, ArchiveActionResult, ArchiveAnalysis, ArchiveFormat,
    DEFAULT_RECURSIVE_MAX_ARCHIVES, DEFAULT_RECURSIVE_MAX_DEPTH,
    DEFAULT_SCAN_MAX_FILES_PER_DIRECTORY, DictionaryProgress, HashcatProgress, RecoveredArchive,
    RecoveryCapabilities, RecoveryCheckpointInfo, RecoveryCheckpointOptions, RecoveryComputeDevice,
    RecoveryComputeMode, RecoveryDictionary, RecoveryError, RecoveryJob, RecoveryMethodCapability,
    RecoveryOperation, RecoveryPhase, RecoveryResult, RecoveryTiming, RecoveryToolPaths,
    RecoveryUpdate, RecursiveRecoveryOptions, RecursiveRecoveryResult, ScopedStemGroupCache,
    SkippedScanDirectory, analyze_archive, analyze_archive_cancellable, available_space,
    check_extraction_limits, create_repaired_archive_copy, delete_recovery_checkpoint,
    detect_archive_format, fingerprint_archive_sha256,
    fingerprint_archive_sha256_with_cancellation, fingerprint_file_sha256,
    list_recovery_checkpoints, path_for_display, probe_recovery_capabilities, recover_and_extract,
    recover_and_extract_lazy, recover_and_extract_recursive_lazy, recovery_checkpoint_info,
    resume_recursive_scan_lazy, run_archive_action, run_archive_action_with_limits,
    same_filesystem_volume,
};
pub use runner::{
    CancellationToken, ProcessOutput, ProcessRequest, ProcessRunnerError, run_process,
    set_low_load, strawberry_perl_path_entries,
};
