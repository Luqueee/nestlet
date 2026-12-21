use std::{sync::Arc, time::Duration};

use nestlet_protocol::v3::{ProcessRoot, ReadFileRequest, control_client::ControlClient};

use crate::control::GuestSession;

const MAX_BYTES: u64 = 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_millis(750);

async fn read(session: &GuestSession, path: &str) -> Option<String> {
    let mut stream = ControlClient::new(session.channel.clone())
        .read_file(ReadFileRequest {
            root: ProcessRoot::Guest as i32,
            path: path.to_owned(),
            max_bytes: MAX_BYTES,
        })
        .await
        .ok()?
        .into_inner();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.message().await.ok()? {
        if bytes.len().checked_add(chunk.data.len())? > MAX_BYTES as usize {
            return None;
        }
        bytes.extend_from_slice(&chunk.data);
    }
    String::from_utf8(bytes).ok()
}

fn cpu(text: &str) -> Option<(u64, u64)> {
    let mut fields = text.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let values = fields
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    if values.len() < 4 {
        return None;
    }
    let total = values
        .iter()
        .try_fold(0u64, |sum, value| sum.checked_add(*value))?;
    let idle = values[3].checked_add(*values.get(4).unwrap_or(&0))?;
    Some((total, idle))
}

fn percent(first: &str, second: &str) -> Option<f64> {
    let (a_total, a_idle) = cpu(first)?;
    let (b_total, b_idle) = cpu(second)?;
    let total = b_total.checked_sub(a_total)?;
    let idle = b_idle.checked_sub(a_idle)?;
    if total == 0 || idle > total {
        return None;
    }
    Some((total - idle) as f64 * 100.0 / total as f64)
}

fn memory(text: &str) -> Option<(u64, u64)> {
    let mut total = None;
    let mut available = None;
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let target = match fields.next()? {
            "MemTotal:" => &mut total,
            "MemAvailable:" => &mut available,
            _ => continue,
        };
        if target.is_some() {
            return None;
        }
        let value = fields.next()?.parse::<u64>().ok()?.checked_mul(1024)?;
        if fields.next()? != "kB" || fields.next().is_some() {
            return None;
        }
        *target = Some(value);
    }
    let total = total.filter(|value| *value > 0)?;
    Some((total.checked_sub(available?)?, total))
}

pub(super) async fn sample(session: Arc<GuestSession>) -> (Option<f64>, Option<(u64, u64)>) {
    sample_with(move |path| {
        let session = session.clone();
        async move { read(&session, path).await }
    })
    .await
}

async fn sample_with<F, Fut>(read: F) -> (Option<f64>, Option<(u64, u64)>)
where
    F: Fn(&'static str) -> Fut,
    Fut: Future<Output = Option<String>>,
{
    let ask = |path| {
        let future = read(path);
        async move {
            tokio::time::timeout(READ_TIMEOUT, future)
                .await
                .ok()
                .flatten()
        }
    };
    let cpu = async {
        let first = ask("/proc/stat").await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let second = ask("/proc/stat").await?;
        percent(&first, &second)
    };
    let memory = async { memory(&ask("/proc/meminfo").await?) };
    tokio::join!(cpu, memory)
}

#[cfg(test)]
mod tests {
    use super::{READ_TIMEOUT, memory, percent, sample_with};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn sampling_preserves_partial_results_and_bounds_an_unresponsive_guest() {
        let calls = AtomicUsize::new(0);
        let (cpu, memory) = sample_with(|path| {
            let call = if path == "/proc/stat" {
                calls.fetch_add(1, Ordering::SeqCst)
            } else {
                0
            };
            async move {
                if path == "/proc/meminfo" {
                    Some("MemTotal: 1024 kB\nMemAvailable: 256 kB\n".into())
                } else if call == 0 {
                    Some("cpu 10 0 10 80\n".into())
                } else {
                    Some("cpu 30 0 20 150\n".into())
                }
            }
        })
        .await;
        assert_eq!(cpu, Some(30.0));
        assert_eq!(memory, Some((768 * 1024, 1024 * 1024)));

        let (cpu, memory) = sample_with(|path| async move {
            if path == "/proc/stat" {
                tokio::time::sleep(READ_TIMEOUT * 2).await;
                None
            } else {
                Some("MemTotal: 10 kB\nMemAvailable: 4 kB\n".into())
            }
        })
        .await;
        assert_eq!(cpu, None);
        assert_eq!(memory, Some((6 * 1024, 10 * 1024)));
        assert_eq!(sample_with(|_| async { None }).await, (None, None));
    }

    #[test]
    fn guest_samples_report_usage_and_reject_invalid_values() {
        assert_eq!(
            percent("cpu 10 0 10 80 0 0 0 0\n", "cpu 30 0 20 150 0 0 0 0\n"),
            Some(30.0)
        );
        assert_eq!(percent("cpu 1 0 1 8\n", "cpu 1 0 1 8\n"), None);
        assert_eq!(percent("cpu 1 0 1 8\n", "cpu 0 0 0 7\n"), None);
        assert_eq!(
            percent("cpu 1 0 1 8\n", "cpu 2 0 1 20\n"),
            Some(100.0 / 13.0)
        );
        assert_eq!(
            memory("MemTotal: 1024 kB\nMemAvailable: 256 kB\n"),
            Some((768 * 1024, 1024 * 1024))
        );
        assert_eq!(memory("MemTotal: 10 kB\nMemAvailable: 11 kB\n"), None);
        assert_eq!(memory("MemTotal: 10 kB\n"), None);
        assert_eq!(
            memory("MemTotal: 10 kB\nMemTotal: 20 kB\nMemAvailable: 1 kB\n"),
            None
        );
    }
}
