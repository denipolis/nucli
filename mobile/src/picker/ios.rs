use std::cell::RefCell;
use std::path::PathBuf;

use block2::RcBlock;
use futures::channel::oneshot::{self, Sender};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_foundation::{NSArray, NSString, NSURL};
use objc2_ui_kit::{UIDocumentPickerDelegate, UIDocumentPickerViewController, UIViewController};
use objc2_uniform_type_identifiers::UTTypeItem;

pub struct State {
    picked: RefCell<Option<Sender<Vec<PathBuf>>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NucliPicker"]
    #[ivars = State]
    struct Picker;

    unsafe impl NSObjectProtocol for Picker {}

    unsafe impl UIDocumentPickerDelegate for Picker {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn picked(&self, _controller: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            let paths = urls.iter().filter_map(|url| url.path().map(|path| PathBuf::from(path.to_string()))).collect();
            self.finish(paths);
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, _controller: &UIDocumentPickerViewController) {
            self.finish(Vec::new());
        }
    }
);

thread_local! {
    static ACTIVE: RefCell<Option<Retained<Picker>>> = const { RefCell::new(None) };
}

impl Picker {
    fn finish(&self, paths: Vec<PathBuf>) {
        if let Some(picked) = self.ivars().picked.borrow_mut().take() {
            let _ = picked.send(paths);
        }
        ACTIVE.with(|active| active.borrow_mut().take());
    }
}

struct GalleryState {
    left: usize,
    paths: Vec<PathBuf>,
    sender: Option<Sender<Vec<PathBuf>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NucliGalleryPicker"]
    #[ivars = RefCell<GalleryState>]
    struct GalleryPicker;

    unsafe impl NSObjectProtocol for GalleryPicker {
        #[unsafe(method(picker:didFinishPicking:))]
        fn did_pick(&self, _picker: &AnyObject, results: &NSArray<AnyObject>) {
        let mut state = self.ivars().borrow_mut();
        state.left = results.len();
        if state.left == 0 {
            drop(state);
            self.done();
            return;
        }
        let type_id: Retained<NSString> = NSString::from_str("public.image");
        for result in results.iter() {
            let provider: *mut NSObject = unsafe { msg_send![&*result, itemProvider] };
            if provider.is_null() {
                state.left -= 1;
                continue;
            }
            let ivars = self.ivars() as *const RefCell<GalleryState>;
            let handler = Box::leak(Box::new(RcBlock::new(move |url: *mut NSObject, _: i8, _: *mut NSObject| {
                let mut state = unsafe { &*ivars }.borrow_mut();
                if !url.is_null() {
                    let url = unsafe { &*(url as *const NSURL) };
                    if let Some(path) = url.path() {
                        state.paths.push(PathBuf::from(path.to_string()));
                    }
                }
                state.left -= 1;
                if state.left == 0 {
                    let paths = std::mem::take(&mut state.paths);
                    if let Some(sender) = state.sender.take() {
                        let _ = sender.send(paths);
                    }
                }
            })));
            let _: () = unsafe {
                msg_send![provider, loadFileRepresentationForTypeIdentifier: &*type_id, completionHandler: &**handler]
            };
        }
        if state.left == 0 {
            drop(state);
            self.done();
        }
    }

        #[unsafe(method(pickerDidCancel:))]
        fn did_cancel(&self) {
            self.done();
        }
    }
);

thread_local! {
    static GALLERY: RefCell<Option<Retained<GalleryPicker>>> = const { RefCell::new(None) };
}

impl GalleryPicker {
    fn done(&self) {
        let paths = std::mem::take(&mut self.ivars().borrow_mut().paths);
        if let Some(sender) = self.ivars().borrow_mut().sender.take() {
            let _ = sender.send(paths);
        }
        GALLERY.with(|gallery| gallery.borrow_mut().take());
    }
}

pub fn pick_gallery() -> oneshot::Receiver<Vec<PathBuf>> {
    let (sender, receiver) = oneshot::channel();
    let Some(mtm) = MainThreadMarker::new() else { return receiver };
    let Some(root) = crate::scanner::ios::root(mtm) else { return receiver };
    let Some(configuration_class) = AnyClass::get(c"PHPickerConfiguration") else { return receiver };
    let configuration: *mut NSObject = unsafe { msg_send![configuration_class, new] };
    let Some(filter_class) = AnyClass::get(c"PHPickerFilter") else { return receiver };
    let filter: *mut NSObject = unsafe { msg_send![filter_class, photosFilter] };
    let _: () = unsafe { msg_send![configuration, setFilter: filter] };
    let Some(picker_class) = AnyClass::get(c"PHPickerViewController") else { return receiver };
    let controller: *mut NSObject = unsafe { msg_send![picker_class, initWithConfiguration: configuration] };
    let picker = GalleryPicker::alloc(mtm).set_ivars(RefCell::new(GalleryState {
        left: 0,
        paths: Vec::new(),
        sender: Some(sender),
    }));
    let picker: Retained<GalleryPicker> = unsafe { msg_send![super(picker), init] };
    let delegate: *mut NSObject = &*picker as *const GalleryPicker as *mut NSObject;
    let _: () = unsafe { msg_send![controller, setDelegate: delegate] };
    let controller: &UIViewController = unsafe { &*(controller as *const UIViewController) };
    root.presentViewController_animated_completion(controller, true, None);
    GALLERY.with(|gallery| *gallery.borrow_mut() = Some(picker));
    receiver
}

pub fn pick() -> oneshot::Receiver<Vec<PathBuf>> {
    let (sender, receiver) = oneshot::channel();
    let Some(mtm) = MainThreadMarker::new() else { return receiver };
    let Some(root) = crate::scanner::ios::root(mtm) else { return receiver };
    let types = NSArray::from_slice(&[unsafe { UTTypeItem }]);
    let controller = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
        UIDocumentPickerViewController::alloc(mtm),
        &types,
        true,
    );
    controller.setAllowsMultipleSelection(true);
    let picker = Picker::alloc(mtm).set_ivars(State { picked: RefCell::new(Some(sender)) });
    let picker: Retained<Picker> = unsafe { msg_send![super(picker), init] };
    controller.setDelegate(Some(ProtocolObject::from_ref(&*picker)));
    root.presentViewController_animated_completion(&controller, true, None);
    ACTIVE.with(|active| *active.borrow_mut() = Some(picker));
    receiver
}
