//! `CommitMachine`: the changes of a running image machine, as one new layer.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tonic::{Code, Status};

use super::{Caller, Inner, VolumeMount, reason, status_of, wire};
use crate::build::stage::{self, BuildDir};
use reason::ErrorReason;

/// Bounds the pause of the machine while its disk file is copied.
const COPY: Duration = Duration::from_secs(60);
const DIFF: Duration = Duration::from_secs(600);

/// `secs` since the epoch as an RFC 3339 UTC time.
pub(super) fn rfc3339(secs: u64) -> String {
    let days = (secs / 86400) as i64;
    let rest = secs % 86400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

impl Inner {
    pub(super) fn commit(
        &self,
        caller: Caller,
        request: wire::PublishMachineImageRequest,
        cancel: &AtomicBool,
    ) -> Result<wire::Image, Status> {
        let settings = self.build.as_ref().ok_or_else(|| {
            reason::status(
                Code::FailedPrecondition,
                ErrorReason::UnsupportedCapability,
                "unsupported capability: commit needs the build VM, which is not configured on this host",
                &[("capability", "commit")],
            )
        })?;
        let tag = crate::images::normalize_tag(&request.tag).map_err(status_of)?;
        // Refused before the work, not after it.
        self.images
            .may_tag(&tag, self.actor(caller))
            .map_err(status_of)?;
        let slot = self.slot(&request.machine_id, caller)?;
        if slot.image_digest.is_empty() {
            return Err(reason::failed_precondition(
                "only a machine that runs an image can be committed; seal a system disk machine instead",
            ));
        }
        // Held until the commit ends. A machine from a snapshot runs without its image, which a
        // commit needs.
        let image = self.images.pin(&slot.image_digest).map_err(status_of)?;
        let dir = BuildDir::create(&self.build_work_root()).map_err(status_of)?;
        let overlay = dir.file("overlay.qcow2");
        let (base, top) = (dir.file("base.raw"), dir.file("top.raw"));
        // The machine is paused only while its disk file is copied.
        {
            let mut owned = slot.resources.lock().unwrap();
            slot.reconcile(&mut owned)?;
            owned
                .instance
                .as_mut()
                .expect("a running machine has its instance")
                .copy_image_disk(&overlay, COPY)
                .map_err(status_of)?;
            drop(owned);
            self.runtime
                .flatten_for_commit(image.layout(), &overlay, &base, &top)
                .map_err(status_of)?;
        }
        let _ = std::fs::remove_file(&overlay);
        stage::blank_image(&dir.output_image(), settings.output_bytes).map_err(status_of)?;
        let _turn = self.take_turn(cancel)?;
        let mounts = [
            VolumeMount {
                image: base.clone(),
                guest_path: "/base".into(),
            },
            VolumeMount {
                image: top.clone(),
                guest_path: "/top".into(),
            },
            VolumeMount {
                image: dir.output_image(),
                guest_path: "/out".into(),
            },
        ];
        self.run_in_builder(
            settings,
            None,
            &mounts,
            "/usr/local/bin/nestlet-commit",
            "umount /out",
            "commit",
            ErrorReason::CommitFailed,
            DIFF,
            cancel,
        )?;
        let layer = dir.file("layer.tar");
        stage::extract(&dir.output_image(), "layer.tar", &layer).map_err(status_of)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let info = self
            .images
            .commit_layer(
                &slot.image_digest,
                &layer,
                &tag,
                &rfc3339(now),
                self.actor(caller),
            )
            .map_err(status_of)?;
        Ok(self.image_message(&info))
    }
}

#[cfg(test)]
mod tests {
    use super::rfc3339;

    #[test]
    fn times_are_rfc3339_utc() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_765_756_800 + 3661), "2025-12-15T01:01:01Z");
    }
}
