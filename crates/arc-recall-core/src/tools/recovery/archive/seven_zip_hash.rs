use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use sevenz_rust::{Archive, Password};

const SEVEN_ZIP_START_HEADER_SIZE: u64 = 32;
const SEVEN_ZIP_AES_CODEC_ID: &[u8] = &[0x06, 0xF1, 0x07, 0x01];
const AES_BLOCK_BYTES: u64 = 16;
const TRUNCATED_TAIL_BYTES: u64 = AES_BLOCK_BYTES * 2;
const MIN_PADDING_ATTACK_BYTES: u64 = 4;

/// Extract a compact `$7z$128$...` AES-CBC padding-attack hash for large
/// unencrypted-header 7z archives without serializing the entire ciphertext.
///
/// Matches the truncated format emitted by `7z2john.pl` when
/// `data_len - unpack_size > 3` and the archive header is readable without a
/// password, returning `None` for encrypted headers, smaller streams, or
/// unsupported coder layouts so the caller falls back to `7z2john`.
pub(in crate::tools::recovery) fn extract_truncated_seven_zip_hash(
    path: &Path,
    min_data_bytes: u64,
) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let archive = Archive::read(&mut file, file_len, Password::empty().as_ref()).ok()?;

    let mut pack_offset = SEVEN_ZIP_START_HEADER_SIZE.checked_add(archive.pack_pos)?;
    let mut pack_index = 0usize;
    let mut substream_crc_index = 0usize;

    for folder in &archive.folders {
        let num_packed = folder.packed_streams.len();
        let pack_end = pack_index.checked_add(num_packed)?;
        if pack_end > archive.pack_sizes.len() {
            return None;
        }
        let folder_packed_total = archive.pack_sizes[pack_index..pack_end]
            .iter()
            .try_fold(0u64, |sum, &size| sum.checked_add(size))?;

        let single_stream_chain = num_packed == 1
            && !folder.coders.is_empty()
            && folder
                .coders
                .iter()
                .all(|coder| coder.num_in_streams == 1 && coder.num_out_streams == 1);

        if single_stream_chain
            && let Some((aes_coder_index, aes_coder)) = folder.ordered_coder_iter().next()
            && aes_coder.decompression_method_id() == SEVEN_ZIP_AES_CODEC_ID
        {
            let data_len = archive.pack_sizes[pack_index];
            let unpack_size = folder.get_unpack_size_at_index(aes_coder_index);
            let padding = data_len.checked_sub(unpack_size)?;
            if data_len < min_data_bytes
                || data_len < TRUNCATED_TAIL_BYTES
                || data_len % AES_BLOCK_BYTES != 0
                || !(MIN_PADDING_ATTACK_BYTES..=AES_BLOCK_BYTES).contains(&padding)
            {
                return None;
            }

            let (cycles_power, salt) = parse_aes_properties(&aes_coder.properties)?;
            let tail_offset = pack_offset
                .checked_add(data_len)?
                .checked_sub(TRUNCATED_TAIL_BYTES)?;
            if tail_offset.checked_add(TRUNCATED_TAIL_BYTES)? > file_len {
                return None;
            }
            let mut tail = [0u8; TRUNCATED_TAIL_BYTES as usize];
            file.seek(SeekFrom::Start(tail_offset)).ok()?;
            file.read_exact(&mut tail).ok()?;

            let crc = folder_digest_crc(folder.has_crc, folder.crc, &archive, substream_crc_index)
                .unwrap_or(0);
            let iv_hex = hex::encode(&tail[..AES_BLOCK_BYTES as usize]);
            let data_hex = hex::encode(&tail[AES_BLOCK_BYTES as usize..]);
            let salt_hex = hex::encode(salt);
            let truncated_unpack = unpack_size % AES_BLOCK_BYTES;

            return Some(format!(
                "$7z$128${cycles_power}${}${salt_hex}$16${iv_hex}${crc}$16${truncated_unpack}${data_hex}",
                salt.len()
            ));
        }

        pack_offset = pack_offset.checked_add(folder_packed_total)?;
        pack_index = pack_end;
        substream_crc_index =
            substream_crc_index.saturating_add(folder.num_unpack_sub_streams.max(1));
    }

    None
}

fn parse_aes_properties(properties: &[u8]) -> Option<(u8, &[u8])> {
    let &first = properties.first()?;
    let cycles_power = first & 0x3f;
    if (first & 0xc0) == 0 {
        return Some((cycles_power, &[]));
    }
    let &second = properties.get(1)?;
    let salt_len = ((first >> 7) & 1) as usize + (second >> 4) as usize;
    let iv_len = ((first >> 6) & 1) as usize + (second & 0x0f) as usize;
    let required = 2usize.checked_add(salt_len)?.checked_add(iv_len)?;
    if properties.len() < required {
        return None;
    }
    Some((cycles_power, &properties[2..2 + salt_len]))
}

fn folder_digest_crc(
    has_crc: bool,
    folder_crc: u64,
    archive: &Archive,
    substream_index: usize,
) -> Option<u32> {
    if has_crc {
        return u32::try_from(folder_crc).ok();
    }
    let sub = archive.sub_streams_info.as_ref()?;
    if sub.has_crc.contains(substream_index) {
        return sub
            .crcs
            .get(substream_index)
            .and_then(|&crc| u32::try_from(crc).ok());
    }
    None
}
