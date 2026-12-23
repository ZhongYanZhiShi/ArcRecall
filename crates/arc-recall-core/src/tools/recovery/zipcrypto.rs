use std::path::Path;

use flate2::{Decompress, FlushDecompress, Status};

use super::RecoveryError;
use super::archive::{SingleZipInspection, ZipCryptoEntrySample, extract_zipcrypto_samples};

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0usize;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};

/// Fast, zero-false-negative pre-filter for legacy ZipCrypto archives whose
/// entries exceed Hashcat's 320 KiB inline `$pkzip2$` limit.
///
/// Every surviving candidate is still verified by 7-Zip before recovery
/// succeeds, so this only eliminates provably invalid candidates in memory.
pub(super) struct ZipCryptoPreFilter {
    samples: Vec<ZipCryptoEntrySample>,
}

impl ZipCryptoPreFilter {
    pub(super) fn from_inspection(
        source: &Path,
        inspection: &SingleZipInspection,
    ) -> Result<Option<Self>, RecoveryError> {
        let samples = extract_zipcrypto_samples(source, inspection)?;
        if samples.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self { samples }))
    }

    pub(super) fn might_match(&self, password: &str) -> bool {
        let utf8 = password.as_bytes();
        if self.matches_bytes(utf8) {
            return true;
        }
        if !password.is_ascii() {
            #[cfg(windows)]
            {
                for encoding in windows_codepage_encodings(password, utf8) {
                    if self.matches_bytes(&encoding) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn matches_bytes(&self, password: &[u8]) -> bool {
        self.samples
            .iter()
            .all(|sample| sample_matches(sample, password))
    }
}

#[inline(always)]
fn crc32_byte(crc: u32, byte: u8) -> u32 {
    (crc >> 8) ^ CRC32_TABLE[((crc ^ u32::from(byte)) & 0xff) as usize]
}

#[inline(always)]
fn update_keys(k0: &mut u32, k1: &mut u32, k2: &mut u32, byte: u8) {
    *k0 = crc32_byte(*k0, byte);
    *k1 = k1
        .wrapping_add(*k0 & 0xff)
        .wrapping_mul(134_775_813)
        .wrapping_add(1);
    *k2 = crc32_byte(*k2, (*k1 >> 24) as u8);
}

#[inline(always)]
fn decrypt_byte(k2: u32) -> u8 {
    let temp = (k2 | 2) as u16;
    ((u32::from(temp) * u32::from(temp ^ 1)) >> 8) as u8
}

fn sample_matches(sample: &ZipCryptoEntrySample, password: &[u8]) -> bool {
    let mut k0: u32 = 0x1234_5678;
    let mut k1: u32 = 0x2345_6789;
    let mut k2: u32 = 0x3456_7890;
    for &byte in password {
        update_keys(&mut k0, &mut k1, &mut k2, byte);
    }

    let mut last = 0u8;
    for &cipher in &sample.enc_header {
        let plain = cipher ^ decrypt_byte(k2);
        update_keys(&mut k0, &mut k1, &mut k2, plain);
        last = plain;
    }

    if !sample.check_bytes.contains(&last) {
        return false;
    }

    if sample.compression_method == 8 && !sample.sample_cipher.is_empty() {
        let len = sample.sample_cipher.len().min(512);
        let mut plain = [0u8; 512];
        for (dst, &cipher) in plain[..len].iter_mut().zip(&sample.sample_cipher[..len]) {
            let value = cipher ^ decrypt_byte(k2);
            update_keys(&mut k0, &mut k1, &mut k2, value);
            *dst = value;
        }
        return valid_raw_deflate_prefix(&plain[..len]);
    }

    true
}

fn valid_raw_deflate_prefix(bytes: &[u8]) -> bool {
    let mut decompressor = Decompress::new(false);
    let mut out = [0u8; 4096];
    let mut in_offset = 0usize;
    for _ in 0..4 {
        if in_offset >= bytes.len() {
            break;
        }
        let before_in = decompressor.total_in();
        let before_out = decompressor.total_out();
        match decompressor.decompress(&bytes[in_offset..], &mut out, FlushDecompress::None) {
            Ok(Status::StreamEnd) => return true,
            Ok(Status::Ok | Status::BufError) => {
                let consumed = (decompressor.total_in() - before_in) as usize;
                let produced = (decompressor.total_out() - before_out) as usize;
                in_offset += consumed;
                if consumed == 0 && produced == 0 {
                    break;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

#[cfg(windows)]
fn windows_codepage_encodings(password: &str, utf8: &[u8]) -> Vec<Vec<u8>> {
    use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP, WideCharToMultiByte};

    let wide: Vec<u16> = password.encode_utf16().collect();
    if wide.is_empty() || wide.len() > i32::MAX as usize {
        return Vec::new();
    }
    let mut results = Vec::with_capacity(2);
    for codepage in [CP_ACP, CP_OEMCP] {
        let len = unsafe {
            WideCharToMultiByte(
                codepage,
                0,
                wide.as_ptr(),
                wide.len() as i32,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        if len <= 0 {
            continue;
        }
        let mut encoded = vec![0u8; len as usize];
        let written = unsafe {
            WideCharToMultiByte(
                codepage,
                0,
                wide.as_ptr(),
                wide.len() as i32,
                encoded.as_mut_ptr(),
                len,
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        if written <= 0 {
            continue;
        }
        encoded.truncate(written as usize);
        if encoded.as_slice() != utf8 && !results.iter().any(|existing| existing == &encoded) {
            results.push(encoded);
        }
    }
    results
}
