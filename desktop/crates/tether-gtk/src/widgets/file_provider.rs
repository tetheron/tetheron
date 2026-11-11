// SPDX-License-Identifier: GPL-3.0-or-later
//! `GdkContentProvider` that offers `text/uri-list` for a file whose path is
//! only known once an asynchronous fetch (`FetchMedia`) completes. The drag
//! starts immediately; the receiver's read blocks until the file is there.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;

use futures::channel::oneshot;
use futures::future::Shared;
use futures::FutureExt;
use gtk::gdk::subclass::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// The eventual local path (`None` = fetch failed).
pub type PathFuture = Shared<oneshot::Receiver<Option<String>>>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct DeferredFileProvider {
        pub path: RefCell<Option<PathFuture>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for DeferredFileProvider {
        const NAME: &'static str = "TetherDeferredFileProvider";
        type Type = super::DeferredFileProvider;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for DeferredFileProvider {}

    impl ContentProviderImpl for DeferredFileProvider {
        fn formats(&self) -> gdk::ContentFormats {
            gdk::ContentFormats::new(&["text/uri-list"])
        }

        fn write_mime_type_future(
            &self,
            mime_type: &str,
            stream: &gio::OutputStream,
            io_priority: glib::Priority,
        ) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            let fut = self.path.borrow().clone();
            let stream = stream.clone();
            let mime = mime_type.to_owned();
            Box::pin(async move {
                if mime != "text/uri-list" {
                    return Err(glib::Error::new(
                        gio::IOErrorEnum::NotSupported,
                        "unsupported mime type",
                    ));
                }
                let Some(fut) = fut else {
                    return Err(glib::Error::new(gio::IOErrorEnum::Failed, "no file"));
                };
                let path = match fut.await {
                    Ok(Some(p)) => p,
                    _ => {
                        return Err(glib::Error::new(
                            gio::IOErrorEnum::Failed,
                            "the file could not be fetched from the phone",
                        ))
                    }
                };
                let uri = gio::File::for_path(&path).uri();
                let data = format!("{uri}\r\n").into_bytes();
                match stream.write_all_future(data, io_priority).await {
                    Ok(_) => Ok(()),
                    Err((_, e)) => Err(e),
                }
            })
        }

        fn value(&self, type_: glib::Type) -> Result<glib::Value, glib::Error> {
            Err(glib::Error::new(
                gio::IOErrorEnum::NotSupported,
                &format!("deferred file cannot be provided as {type_}"),
            ))
        }
    }
}

glib::wrapper! {
    pub struct DeferredFileProvider(ObjectSubclass<imp::DeferredFileProvider>)
        @extends gdk::ContentProvider;
}

impl DeferredFileProvider {
    /// Provider for a file that `fut` resolves to.
    pub fn new(fut: PathFuture) -> Self {
        let p: Self = glib::Object::new();
        *p.imp().path.borrow_mut() = Some(fut);
        p
    }

    /// Helper: a sender/future pair for callers that resolve the path later.
    pub fn channel() -> (oneshot::Sender<Option<String>>, PathFuture) {
        let (tx, rx) = oneshot::channel();
        (tx, rx.shared())
    }
}
