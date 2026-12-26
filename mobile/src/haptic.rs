#[cfg(target_os = "ios")]
mod touch {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};

    pub fn select() {
        unsafe {
            let generator: Retained<AnyObject> = msg_send![class!(UISelectionFeedbackGenerator), new];
            let _: () = msg_send![&*generator, selectionChanged];
        }
    }

    pub fn press() {
        unsafe {
            let generator: Retained<AnyObject> = msg_send![class!(UIImpactFeedbackGenerator), new];
            let _: () = msg_send![&*generator, impactOccurred];
        }
    }

    pub fn success() {
        unsafe {
            let generator: Retained<AnyObject> = msg_send![class!(UINotificationFeedbackGenerator), new];
            let _: () = msg_send![&*generator, notificationOccurred: 0isize];
        }
    }
}

#[cfg(not(target_os = "ios"))]
mod touch {
    pub fn select() {}
    pub fn press() {}
    pub fn success() {}
}

pub use touch::{press, select, success};
