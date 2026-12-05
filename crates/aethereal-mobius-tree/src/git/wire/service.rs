//! `Service`: the two Smart HTTP services a client talks to, and the content types each sends (ADR-0068).

/// A Git Smart HTTP service, named as `info/refs?service=` and the request path name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Service {
    /// `git-upload-pack`: the remote sends objects, for a fetch.
    UploadPack,
    /// `git-receive-pack`: the remote receives objects and moves refs, for a push.
    ReceivePack,
}

impl Service {
    /// The service's name: `git-upload-pack` or `git-receive-pack`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UploadPack => "git-upload-pack",
            Self::ReceivePack => "git-receive-pack",
        }
    }

    /// The content type of the service's ref advertisement, the response to `GET info/refs?service=<service>`.
    #[must_use]
    pub const fn advertisement_content_type(self) -> &'static str {
        match self {
            Self::UploadPack => "application/x-git-upload-pack-advertisement",
            Self::ReceivePack => "application/x-git-receive-pack-advertisement",
        }
    }

    /// The content type of a request `POST`ed to the service.
    #[must_use]
    pub const fn request_content_type(self) -> &'static str {
        match self {
            Self::UploadPack => "application/x-git-upload-pack-request",
            Self::ReceivePack => "application/x-git-receive-pack-request",
        }
    }

    /// The content type of the service's response to a request.
    #[must_use]
    pub const fn result_content_type(self) -> &'static str {
        match self {
            Self::UploadPack => "application/x-git-upload-pack-result",
            Self::ReceivePack => "application/x-git-receive-pack-result",
        }
    }
}
