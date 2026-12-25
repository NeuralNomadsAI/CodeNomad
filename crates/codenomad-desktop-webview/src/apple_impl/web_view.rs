//! `WKWebView` for iOS: `objc2-web-kit` declares the class for AppKit only. The names and
//! signatures match its macOS binding, so the shared code calls either one.
use objc2::{
    MainThreadOnly, extern_class, extern_methods,
    rc::{Allocated, Retained},
    runtime::{NSObject, ProtocolObject},
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSURL, NSURLRequest};
use objc2_web_kit::{WKNavigation, WKNavigationDelegate, WKUIDelegate, WKWebViewConfiguration};

extern_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WKWebView"]
    #[derive(Debug, PartialEq, Eq, Hash)]
    pub(super) struct WKWebView;
);

#[allow(non_snake_case)]
impl WKWebView {
    extern_methods!(
        #[unsafe(method(initWithFrame:configuration:))]
        #[unsafe(method_family = init)]
        pub(super) unsafe fn initWithFrame_configuration(
            this: Allocated<Self>,
            frame: CGRect,
            configuration: &WKWebViewConfiguration,
        ) -> Retained<Self>;

        #[unsafe(method(configuration))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn configuration(&self) -> Retained<WKWebViewConfiguration>;

        #[unsafe(method(URL))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn URL(&self) -> Option<Retained<NSURL>>;

        #[unsafe(method(canGoBack))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn canGoBack(&self) -> bool;

        #[unsafe(method(canGoForward))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn canGoForward(&self) -> bool;

        #[unsafe(method(isLoading))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn isLoading(&self) -> bool;

        #[unsafe(method(loadRequest:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn loadRequest(
            &self,
            request: &NSURLRequest,
        ) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(goBack))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn goBack(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(goForward))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn goForward(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(reload))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn reload(&self) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(stopLoading))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn stopLoading(&self);

        #[unsafe(method(setAllowsBackForwardNavigationGestures:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn setAllowsBackForwardNavigationGestures(&self, allows: bool);

        #[unsafe(method(setAllowsLinkPreview:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn setAllowsLinkPreview(&self, allows: bool);

        #[unsafe(method(setNavigationDelegate:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn setNavigationDelegate(
            &self,
            delegate: Option<&ProtocolObject<dyn WKNavigationDelegate>>,
        );

        #[unsafe(method(setUIDelegate:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn setUIDelegate(
            &self,
            delegate: Option<&ProtocolObject<dyn WKUIDelegate>>,
        );

        // Inherited from `UIView`.
        #[unsafe(method(setHidden:))]
        #[unsafe(method_family = none)]
        pub(super) fn setHidden(&self, hidden: bool);

        #[unsafe(method(setFrame:))]
        #[unsafe(method_family = none)]
        pub(super) fn setFrame(&self, frame: CGRect);

        #[unsafe(method(removeFromSuperview))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn removeFromSuperview(&self);
    );
}
