use crate::models::HashResult;
use md5::{Digest as Md5Digest, Md5};
use sha2::Sha256;
use std::path::Path;
use tokio::io::AsyncReadExt;

const HASH_BUF_SIZE: usize = 256 * 1024;

/// Streamingly computes both SHA-256 and MD5 of a file in a single pass.
/// If `expected_hash` is provided, compares case-insensitively against either
/// the computed SHA-256 or MD5 hex digest (stripping optional `sha256:` / `md5:` prefixes).
pub async fn compute_file_hashes(
    path: &Path,
    expected_hash: Option<&str>,
) -> Result<HashResult, String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| format!("Failed to open file for hashing {:?}: {}", path, e))?;

    let mut sha256_hasher = Sha256::new();
    let mut md5_hasher = Md5::new();
    let mut buffer = vec![0u8; HASH_BUF_SIZE];

    loop {
        let n = file
            .read(&mut buffer)
            .await
            .map_err(|e| format!("Failed reading file during hashing: {}", e))?;
        if n == 0 {
            break;
        }
        let slice = &buffer[..n];
        sha256_hasher.update(slice);
        md5_hasher.update(slice);
    }

    let sha256 = hex::encode(sha256_hasher.finalize());
    let md5 = hex::encode(md5_hasher.finalize());
    let matched = match_expected_hash(&sha256, &md5, expected_hash);

    Ok(HashResult {
        sha256,
        md5,
        matched,
    })
}

pub fn match_expected_hash(
    sha256: &str,
    md5: &str,
    expected_hash: Option<&str>,
) -> Option<bool> {
    let raw = expected_hash?.trim();
    if raw.is_empty() {
        return None;
    }

    let normalized = raw
        .strip_prefix("sha256:")
        .or_else(|| raw.strip_prefix("SHA256:"))
        .or_else(|| raw.strip_prefix("md5:"))
        .or_else(|| raw.strip_prefix("MD5:"))
        .unwrap_or(raw)
        .trim()
        .to_ascii_lowercase();

    if normalized.is_empty() {
        return None;
    }

    Some(normalized == sha256.to_ascii_lowercase() || normalized == md5.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn test_compute_file_hashes_matches_sha256_and_md5() {
        let mut path = std::env::temp_dir();
        path.push(format!("hdm_hash_test_{}.bin", uuid::Uuid::new_v4()));

        {
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(b"Hyper Download Manager").unwrap();
        }

        // Known hashes for "Hyper Download Manager"
        let res = compute_file_hashes(&path, None).await.unwrap();
        assert_eq!(res.sha256.len(), 64);
        assert_eq!(res.md5.len(), 32);
        assert_eq!(res.matched, None);

        // Case-insensitive SHA-256 match
        let upper_sha = res.sha256.to_ascii_uppercase();
        let res_sha = compute_file_hashes(&path, Some(&upper_sha)).await.unwrap();
        assert_eq!(res_sha.matched, Some(true));

        // Prefixed MD5 match
        let prefixed_md5 = format!("md5:{}", res.md5.to_ascii_uppercase());
        let res_md5 = compute_file_hashes(&path, Some(&prefixed_md5))
            .await
            .unwrap();
        assert_eq!(res_md5.matched, Some(true));

        // Mismatch
        let res_bad = compute_file_hashes(&path, Some("deadbeef")).await.unwrap();
        assert_eq!(res_bad.matched, Some(false));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_match_expected_hash_edge_cases() {
        let sha = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let md5 = "d41d8cd98f00b204e9800998ecf8427e";

        assert_eq!(match_expected_hash(sha, md5, None), None);
        assert_eq!(match_expected_hash(sha, md5, Some("   ")), None);
        assert_eq!(match_expected_hash(sha, md5, Some(sha)), Some(true));
        assert_eq!(
            match_expected_hash(sha, md5, Some("SHA256:E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855")),
            Some(true)
        );
        assert_eq!(match_expected_hash(sha, md5, Some(md5)), Some(true));
        assert_eq!(match_expected_hash(sha, md5, Some("0000")), Some(false));
    }
}
