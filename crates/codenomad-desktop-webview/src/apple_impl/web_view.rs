//! `WKWebView` for iOS: `objc2-web-kit` declares the class for AppKit only. The names and
//! signatures match its macOS binding, so the shared code calls either one.
use objc2::{
    MainThreadOnly, extern_class, extern_methods,
    rc::{Allocated, Retained},
    runtime::{AnyObject, NSObject, ProtocolObject},
};
use objc2_core_foundation::CGRect;
use objc2_foundation::{NSDictionary, NSError, NSString, NSURL, NSURLRequest};
use objc2_web_kit::{
    WKBackForwardList, WKBackForwardListItem, WKContentWorld, WKFrameInfo, WKNavigation,
    WKNavigationDelegate, WKSnapshotConfiguration, WKUIDelegate, WKWebViewConfiguration,
};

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

        #[unsafe(method(loadHTMLString:baseURL:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn loadHTMLString_baseURL(
            &self,
            html: &NSString,
            base_url: Option<&NSURL>,
        ) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(URL))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn URL(&self) -> Option<Retained<NSURL>>;

        #[unsafe(method(title))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn title(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(backForwardList))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn backForwardList(&self) -> Retained<WKBackForwardList>;

        #[unsafe(method(goToBackForwardListItem:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn goToBackForwardListItem(
            &self,
            item: &WKBackForwardListItem,
        ) -> Option<Retained<WKNavigation>>;

        #[unsafe(method(evaluateJavaScript:inFrame:inContentWorld:completionHandler:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &self,
            script: &NSString,
            frame: Option<&WKFrameInfo>,
            world: &WKContentWorld,
            completion: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );

        #[unsafe(method(callAsyncJavaScript:arguments:inFrame:inContentWorld:completionHandler:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
            &self,
            body: &NSString,
            arguments: Option<&NSDictionary<NSString, AnyObject>>,
            frame: Option<&WKFrameInfo>,
            world: &WKContentWorld,
            completion: Option<&block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>>,
        );

        // The image is a `UIImage`; AppKit's binding has an `NSImage` here.
        #[unsafe(method(takeSnapshotWithConfiguration:completionHandler:))]
        #[unsafe(method_family = none)]
        pub(super) unsafe fn takeSnapshotWithConfiguration_completionHandler(
            &self,
            configuration: Option<&WKSnapshotConfiguration>,
            completion: &block2::DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>,
        );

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
        #[unsafe(method(window))]
        #[unsafe(method_family = none)]
        pub(super) fn window(&self) -> Option<Retained<AnyObject>>;

        #[unsafe(method(setHidden:))]
        #[unsafe(method_family = none)]
        pub(super) fn setHidden(&self, hidden: bool);

        #[unsafe(method(setFrame:))]
        #[unsafe(method_family = none)]
        pub(super) fn setFrame(&self, frame: CGRect);

        #[unsafe(method(removeFromSuperview))]
        #[unsafe(method_family = none)]
        pub(super) fn removeFromSuperview(&self);
    );
}
