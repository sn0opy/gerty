use anyhow::{Result, bail};

pub const USER_AGENT: &str = concat!("gerty/", env!("CARGO_PKG_VERSION"));

/// Streams a response body into `sink`, refusing it once it exceeds `max` bytes.
pub async fn read_capped(
    resp: &mut reqwest::Response,
    max: usize,
    mut sink: impl FnMut(&[u8]) -> Result<()>,
) -> Result<usize> {
    if resp.content_length().is_some_and(|len| len > max as u64) {
        bail!("body larger than {max} bytes");
    }
    let mut total = 0;
    while let Some(chunk) = resp.chunk().await? {
        total += chunk.len();
        if total > max {
            bail!("body larger than {max} bytes");
        }
        sink(&chunk)?;
    }
    Ok(total)
}
