// SPDX-License-Identifier: GPL-3.0-or-later
//! `GdkContentProvider` that offers `text/uri-list` for files whose paths are
//! only known once an asynchronous fetch (`FetchMedia`) completes. The drag
//! starts immediately; the receiver's read blocks until the files are there.
//! With several files, the ones that could not be fetched are left out.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;

use futures::channel::oneshot;
use futures::future::Shared;
use futures::FutureExt;
use gtk::gdk::subclass::prelude::*;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// Starts the fetches of a provider and returns their results.
type Starter = Box<dyn FnOnce() -> Vec<PathFuture>>;

/// The eventual local path (`None` = fetch failed).
pub type PathFuture = Shared<oneshot::Receiver<Option<String>>>;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct DeferredFileProvider {
        pub paths: RefCell<Vec<PathFuture>>,
        /// Starts the fetches when the receiver first asks for the data, so
        /// a drag that is dropped nowhere downloads nothing.
        pub start: RefCell<Option<Starter>>,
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
            if let Some(start) = self.start.take() {
                *self.paths.borrow_mut() = start();
            }
            let futs = self.paths.borrow().clone();
            let stream = stream.clone();
            let mime = mime_type.to_owned();
            Box::pin(async move {
                if mime != "text/uri-list" {
                    return Err(glib::Error::new(
                        gio::IOErrorEnum::NotSupported,
                        "unsupported mime type",
                    ));
                }
                if futs.is_empty() {
                    return Err(glib::Error::new(gio::IOErrorEnum::Failed, "no file"));
                }
                let mut data = String::new();
                for path in futures::future::join_all(futs).await {
                    if let Ok(Some(path)) = path {
                        data.push_str(&gio::File::for_path(&path).uri());
                        data.push_str("\r\n");
                    }
                }
                if data.is_empty() {
                    return Err(glib::Error::new(
                        gio::IOErrorEnum::Failed,
                        "the file could not be fetched from the phone",
                    ));
                }
                let data = data.into_bytes();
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
    /// Provider for the files that the futures from `start` resolve to.
    /// `start` runs when the data is first asked for (on drop).
    pub fn new(start: impl FnOnce() -> Vec<PathFuture> + 'static) -> Self {
        let p: Self = glib::Object::new();
        *p.imp().start.borrow_mut() = Some(Box::new(start));
        p
    }

    /// Helper: a sender/future pair for callers that resolve the path later.
    pub fn channel() -> (oneshot::Sender<Option<String>>, PathFuture) {
        let (tx, rx) = oneshot::channel();
        (tx, rx.shared())
    }
}
