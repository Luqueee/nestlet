//! The image catalog over the wire: archives in and out, pulls, tags and removals.

use std::{
    io,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
};

use tokio_stream::{Stream, StreamExt};
use tonic::{Code, Response, Status};

use super::{Caller, Inner, Service, blocking, send_stream, status_of, timestamp, wire};
use crate::host_grpc::reason::{self, ErrorReason};
use crate::{ImageInfo, ImagePin, PullLimits, Reference, pull_layout};

/// The failures of a pull that name no reason of their own: the registry refused or lacks the image.
pub(super) fn pull_status(error: io::Error, registry: &str, image: &str) -> Status {
    let (code, failure) = match error.kind() {
        io::ErrorKind::PermissionDenied => (Code::PermissionDenied, ErrorReason::RegistryDenied),
        io::ErrorKind::NotFound => (Code::NotFound, ErrorReason::ImageNotFoundInRegistry),
        _ => return status_of(error),
    };
    reason::from_io_or(
        code,
        failure,
        &[("registry", registry), ("image", image)],
        &error,
    )
}

fn image(info: &ImageInfo, host_id: &str) -> wire::Image {
    wire::Image {
        host_id: host_id.to_owned(),
        digest: info.digest.clone(),
        tags: info.tags.clone(),
        size_bytes: info.size_bytes,
        create_time: (info.created_unix_ms != 0).then(|| timestamp(info.created_unix_ms)),
        os: info.os.clone(),
        architecture: info.architecture.clone(),
    }
}

/// Removes a staged upload however the request ends.
struct Staged(PathBuf);

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Sends what `save` writes as stream chunks of at most 1 MiB, in order.
struct ChunkWriter {
    sender: tokio::sync::mpsc::Sender<Result<wire::SaveImageResponse, Status>>,
    buffer: Vec<u8>,
    shutdown: tokio::sync::watch::Receiver<bool>,
    runtime: tokio::runtime::Handle,
}

const IMAGE_CHUNK: usize = 1 << 20;

impl ChunkWriter {
    fn send(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let data = std::mem::take(&mut self.buffer);
        let part = wire::save_image_response::Part::Data(data);
        self.runtime
            .block_on(send_stream(
                &self.sender,
                Ok(wire::SaveImageResponse { part: Some(part) }),
                &mut self.shutdown,
            ))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the caller or host went away"))
    }
}

impl io::Write for ChunkWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= IMAGE_CHUNK {
            self.send()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()
    }
}

impl Inner {
    /// The reference a caller named, after checking that a handle came from this host.
    pub(super) fn image_reference(&self, image: Option<wire::ImageRef>) -> Result<String, Status> {
        let image =
            image.ok_or_else(|| reason::invalid_argument("an image reference is required"))?;
        if !image.host_id.is_empty() && image.host_id != self.images.host_id() {
            return Err(reason::not_found("unknown image"));
        }
        Ok(image.reference)
    }

    /// Pull `reference` into the catalog under the registry policy and the pull limits. A tag
    /// reference is stored under its canonical tag, a digest reference untagged.
    async fn fetch(
        self: &Arc<Self>,
        reference: &Reference,
        platform: Option<&str>,
    ) -> Result<(ImageInfo, ImagePin), Status> {
        /// Staging directory of a pull, removed when the pull ends or its caller goes away.
        struct Staging(PathBuf);
        impl Drop for Staging {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        /// One of the few pulls allowed at once.
        struct PullSlot(Arc<Inner>);
        impl Drop for PullSlot {
            fn drop(&mut self) {
                self.0.pulls.fetch_sub(1, Ordering::SeqCst);
            }
        }
        const MAX_PULLS: usize = 2;
        if self.registries.names().is_empty() {
            return Err(reason::failed_precondition(
                "this host has no registries configured",
            ));
        }
        if self.pulls.fetch_add(1, Ordering::SeqCst) >= MAX_PULLS {
            self.pulls.fetch_sub(1, Ordering::SeqCst);
            return Err(reason::resource_exhausted("too many pulls in progress"));
        }
        let _slot = PullSlot(self.clone());
        let staging = Staging(self.images.staging_layout().map_err(status_of)?);
        let limits = PullLimits {
            max_bytes: self.images.limits().max_archive_bytes,
        };
        let name = format!(
            "{}/{}:{}",
            reference.registry,
            reference.repository,
            reference.target_text()
        );
        eprintln!("nestletd: pulling {name}");
        let pulled = pull_layout(&self.registries, reference, platform, &staging.0, limits)
            .await
            .map_err(|error| pull_status(error, &reference.registry, &name));
        if let Err(status) = &pulled {
            eprintln!("nestletd: pull of {name} failed: {}", status.message());
        }
        pulled?;
        let (inner, path, tag) = (self.clone(), staging.0.clone(), reference.tag_name());
        let (info, pin) = blocking(move || {
            let pulled = inner
                .images
                .import_pulled(&path, tag.as_deref())
                .map_err(status_of)?;
            #[cfg(target_os = "linux")]
            if let Some((prepared, limit)) = &inner.eviction
                && let Err(error) = inner
                    .disk_snapshots
                    .images()
                    .and_then(|held| inner.images.evict(prepared, *limit, &held))
            {
                // The image is there; making room is tried again after the next pull.
                eprintln!("nestletd: cannot evict images: {error}");
            }
            Ok(pulled)
        })
        .await?
        .into_inner();
        eprintln!("nestletd: pulled {name} as {}", info.digest);
        Ok((info, pin))
    }

    /// Hold the image a machine is about to start from, pulling it when it is missing and the
    /// host permits. Concurrent starts of one reference share one pull: they take turns on its
    /// lock and the later ones find the image the first pulled.
    pub(super) async fn ensure_image(self: &Arc<Self>, text: &str) -> Result<ImagePin, Status> {
        let pin = || {
            let (inner, text) = (self.clone(), text.to_owned());
            blocking(move || inner.images.pin(&text).map_err(status_of))
        };
        let missing = match pin().await {
            Err(status) if status.code() == Code::NotFound => status,
            pinned => return pinned.map(Response::into_inner),
        };
        // An image ID names catalog content only; with pulling off the catalog is all there is.
        if text.starts_with("sha256:") || self.registries.names().is_empty() {
            return Err(missing);
        }
        let reference = Reference::parse(text).map_err(status_of)?;
        let key = reference.tag_name().unwrap_or_else(|| {
            format!(
                "{}/{}@{}",
                reference.registry,
                reference.repository,
                reference.target_text()
            )
        });
        // The entry goes when the last holder leaves, so the map holds only references in flight.
        struct Turn {
            inner: Arc<Inner>,
            key: String,
            lock: Arc<tokio::sync::Mutex<()>>,
        }
        impl Drop for Turn {
            fn drop(&mut self) {
                let mut turns = self.inner.pull_turns.lock().unwrap();
                if Arc::strong_count(&self.lock) == 2 {
                    turns.remove(&self.key);
                }
            }
        }
        let lock = self
            .pull_turns
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let turn = Turn {
            inner: self.clone(),
            key,
            lock,
        };
        let _held = turn.lock.clone().lock_owned().await;
        match pin().await {
            Err(status) if status.code() == Code::NotFound => {}
            pinned => return pinned.map(Response::into_inner),
        }
        self.fetch(&reference, None).await.map(|(_, pin)| pin)
    }

    pub(super) fn image_message(&self, info: &ImageInfo) -> wire::Image {
        image(info, self.images.host_id())
    }
}

// The requests that name an image carry the same two fields as the `ImageRef` nested in others.
macro_rules! image_ref_from {
    ($($request:ty),*) => {$(
        impl From<$request> for wire::ImageRef {
            fn from(request: $request) -> Self {
                Self { host_id: request.host_id, reference: request.reference }
            }
        }
    )*};
}
image_ref_from!(
    wire::SaveImageRequest,
    wire::InspectImageRequest,
    wire::RemoveImageRequest
);

impl Service {
    pub(crate) async fn load_image_stream<S>(
        &self,
        caller: Caller,
        mut stream: S,
    ) -> Result<Response<wire::Image>, Status>
    where
        S: Stream<Item = Result<wire::LoadImageRequest, Status>> + Unpin + Send,
    {
        use wire::load_image_request::Part;
        let inner = self.inner()?;
        let tag = match stream
            .next()
            .await
            .transpose()
            .map_err(reason::ensure)?
            .and_then(|chunk| chunk.part)
        {
            Some(Part::Header(header)) => header.tag,
            _ => {
                return Err(reason::invalid_argument(
                    "the first message must be the header",
                ));
            }
        };
        let path = inner.images.staging_file().map_err(status_of)?;
        let _staged = Staged(path.clone());
        let max = inner.images.limits().max_archive_bytes;
        let mut file = Some(std::fs::File::create(&path).map_err(status_of)?);
        let mut written = 0u64;
        while let Some(chunk) = stream.next().await.transpose().map_err(reason::ensure)? {
            let Some(Part::Data(data)) = chunk.part else {
                return Err(reason::invalid_argument(
                    "expected archive data after the header",
                ));
            };
            written += data.len() as u64;
            if written > max {
                return Err(reason::resource_exhausted(
                    "the archive is larger than the host accepts",
                ));
            }
            let mut out = file.take().expect("the file is put back after every write");
            file = Some(
                tokio::task::spawn_blocking(move || {
                    io::Write::write_all(&mut out, &data).map(|()| out)
                })
                .await
                .map_err(|_| reason::internal("machine task failed"))?
                .map_err(status_of)?,
            );
        }
        drop(file);
        blocking(move || {
            let tag = (!tag.is_empty()).then_some(tag);
            let info = inner
                .images
                .load(&path, tag.as_deref(), inner.actor(caller))
                .map_err(status_of)?;
            Ok(inner.image_message(&info))
        })
        .await
    }

    pub(crate) async fn op_save_image(
        &self,
        request: wire::SaveImageRequest,
    ) -> Result<
        Response<tokio_stream::wrappers::ReceiverStream<Result<wire::SaveImageResponse, Status>>>,
        Status,
    > {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        // Resolve now so that an unknown image is an RPC error, not a broken stream.
        // Keep admission while the blocking lookup runs, even if its future is dropped.
        let guard = inner.enter_stream()?;
        let known = reference.clone();
        let lookup = inner.clone();
        let guard = blocking(move || {
            lookup.images.inspect(&known).map_err(status_of)?;
            Ok(guard)
        })
        .await?
        .into_inner();
        let shutdown = inner.stream_shutdown.subscribe();
        let runtime = tokio::runtime::Handle::current();
        let (sender, receiver) = tokio::sync::mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let mut writer = ChunkWriter {
                sender: sender.clone(),
                buffer: Vec::new(),
                shutdown,
                runtime,
            };
            let result = inner
                .images
                .save(&reference, &mut writer)
                .and_then(|()| io::Write::flush(&mut writer));
            if let Err(error) = result {
                let _ = writer.runtime.block_on(send_stream(
                    &sender,
                    Err(status_of(error)),
                    &mut writer.shutdown,
                ));
            }
        });
        Ok(Response::new(tokio_stream::wrappers::ReceiverStream::new(
            receiver,
        )))
    }

    pub(crate) async fn op_list_images(
        &self,
        request: wire::ListImagesRequest,
    ) -> Result<Response<wire::ListImagesResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            // Sorted by digest, which is unique: the cursor of the walk.
            let images = inner.images.list().map_err(status_of)?;
            let (images, next_page_token) = crate::host_grpc::paging::page(
                "images",
                request.page_size,
                &request.page_token,
                images,
                |info| info.digest.as_str(),
            )
            .map_err(|status| *status)?;
            Ok(wire::ListImagesResponse {
                images: images
                    .iter()
                    .map(|info| inner.image_message(info))
                    .collect(),
                next_page_token,
            })
        })
        .await
    }

    pub(crate) async fn op_inspect_image(
        &self,
        request: wire::InspectImageRequest,
    ) -> Result<Response<wire::InspectImageResponse>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        blocking(move || {
            let detail = inner.images.inspect(&reference).map_err(status_of)?;
            Ok(wire::InspectImageResponse {
                image: Some(inner.image_message(&detail.info)),
                layers: detail
                    .layers
                    .iter()
                    .map(|layer| wire::ImageLayer {
                        digest: layer.digest.clone(),
                        size_bytes: layer.size,
                        media_type: layer.media_type.clone(),
                    })
                    .collect(),
                config_json: detail.config_json,
            })
        })
        .await
    }

    pub(crate) async fn op_pull_image(
        &self,
        request: wire::PullImageRequest,
    ) -> Result<Response<wire::Image>, Status> {
        let inner = self.inner()?;
        // Everything that can be refused is refused before any network access.
        let reference = Reference::parse(&request.reference).map_err(status_of)?;
        let platform = (!request.platform.is_empty()).then_some(request.platform.as_str());
        let (info, _) = inner.fetch(&reference, platform).await?;
        Ok(Response::new(inner.image_message(&info)))
    }

    pub(crate) async fn op_tag_image(
        &self,
        caller: Caller,
        request: wire::TagImageRequest,
    ) -> Result<Response<wire::Image>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(request.image)?;
        blocking(move || {
            let info = inner
                .images
                .tag(&reference, &request.tag, inner.actor(caller))
                .map_err(status_of)?;
            Ok(inner.image_message(&info))
        })
        .await
    }

    pub(crate) async fn op_remove_image(
        &self,
        caller: Caller,
        request: wire::RemoveImageRequest,
    ) -> Result<Response<wire::RemoveImageResponse>, Status> {
        let inner = self.inner()?;
        let reference = inner.image_reference(Some(request.into()))?;
        blocking(move || {
            let (info, content_deleted) = inner
                .images
                .remove(&reference, inner.actor(caller))
                .map_err(status_of)?;
            Ok(wire::RemoveImageResponse {
                image: Some(inner.image_message(&info)),
                content_deleted,
            })
        })
        .await
    }

    pub(crate) async fn op_prune_images(
        &self,
        caller: Caller,
        _: wire::PruneImagesRequest,
    ) -> Result<Response<wire::PruneImagesResponse>, Status> {
        let inner = self.inner()?;
        blocking(move || {
            let pruned = inner.images.prune(inner.actor(caller)).map_err(status_of)?;
            Ok(wire::PruneImagesResponse {
                removed_digests: pruned.removed,
                reclaimed_bytes: pruned.reclaimed_bytes + inner.prune_build_cache(),
            })
        })
        .await
    }
}
