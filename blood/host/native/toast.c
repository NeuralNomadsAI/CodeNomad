// Windows toasts through WinRT (../notifications.blood). Elsewhere these only satisfy the linker.
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef _WIN32
#define COBJMACROS
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#include <windows.h>
#include <roapi.h>
#include <shobjidl.h>
#include <winstring.h>
#include <windows.data.xml.dom.h>
#include <windows.ui.notifications.h>

typedef __x_ABI_CWindows_CUI_CNotifications_CIToastNotificationManagerStatics Manager;
typedef __x_ABI_CWindows_CUI_CNotifications_CIToastNotificationFactory Factory;
typedef __x_ABI_CWindows_CUI_CNotifications_CIToastNotifier Notifier;
typedef __x_ABI_CWindows_CUI_CNotifications_CIToastNotification Toast;
typedef __x_ABI_CWindows_CUI_CNotifications_CIToastNotification2 Toast2;
typedef __x_ABI_CWindows_CData_CXml_CDom_CIXmlDocument Xml;
typedef __x_ABI_CWindows_CData_CXml_CDom_CIXmlDocumentIO XmlIo;
typedef __FITypedEventHandler_2_Windows__CUI__CNotifications__CToastNotification_IInspectable Handler;

static const GUID iid_manager = {0x50ac103f, 0xd235, 0x4598, {0xbb, 0xef, 0x98, 0xfe, 0x4d, 0x1a, 0x3a, 0xd4}};
static const GUID iid_manager2 = {0x7ab93c52, 0x0e48, 0x4750, {0xba, 0x9d, 0x1a, 0x41, 0x13, 0x98, 0x18, 0x47}};
static const GUID iid_factory = {0x04124b20, 0x82c6, 0x4229, {0xb1, 0x09, 0xfd, 0x9e, 0xd4, 0x66, 0x2b, 0x53}};
static const GUID iid_toast2 = {0x9dfb9fd1, 0x143a, 0x490e, {0x90, 0xbf, 0xb9, 0xfb, 0xa7, 0x13, 0x2d, 0xe7}};
static const GUID iid_xml = {0xf7f3a506, 0x1e87, 0x42d6, {0xbc, 0xfb, 0xb8, 0xc8, 0x09, 0xfa, 0x54, 0x94}};
static const GUID iid_xml_io = {0x6cd0e74e, 0xee65, 0x4489, {0x9e, 0xbf, 0xca, 0x43, 0xe8, 0x7b, 0xa6, 0x37}};
static const GUID iid_handler = {0xab54de2d, 0x97d9, 0x5528, {0xb6, 0xad, 0x10, 0x5a, 0xfe, 0x15, 0x65, 0x30}};
static const GUID iid_agile = {0x94ea2b94, 0xe9cc, 0x49e0, {0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90}};

#define CLICKS 32
static uint64_t clicks[CLICKS];
static size_t click_count;
static SRWLOCK click_lock = SRWLOCK_INIT;
static CONDITION_VARIABLE clicked = CONDITION_VARIABLE_INIT;
static bool closing;

typedef struct {
    Handler iface;
    atomic_ulong refs;
    uint64_t id;
    atomic_bool fired;
} Click;

static HRESULT STDMETHODCALLTYPE click_query(Handler *self, REFIID iid, void **out) {
    if (!IsEqualGUID(iid, &IID_IUnknown) && !IsEqualGUID(iid, &iid_agile) && !IsEqualGUID(iid, &iid_handler)) {
        *out = NULL;
        return E_NOINTERFACE;
    }
    atomic_fetch_add(&((Click *)self)->refs, 1);
    *out = self;
    return S_OK;
}
static ULONG STDMETHODCALLTYPE click_add(Handler *self) { return atomic_fetch_add(&((Click *)self)->refs, 1) + 1; }
static ULONG STDMETHODCALLTYPE click_release(Handler *self) {
    ULONG left = atomic_fetch_sub(&((Click *)self)->refs, 1) - 1;
    if (!left) free(self);
    return left;
}
static HRESULT STDMETHODCALLTYPE click_invoke(Handler *self, Toast *sender, IInspectable *args) {
    (void)sender, (void)args;
    Click *click = (Click *)self;
    if (atomic_exchange(&click->fired, true)) return S_OK;
    AcquireSRWLockExclusive(&click_lock);
    if (click_count < CLICKS) clicks[click_count++] = click->id;
    ReleaseSRWLockExclusive(&click_lock);
    WakeAllConditionVariable(&clicked);
    return S_OK;
}
static __FITypedEventHandler_2_Windows__CUI__CNotifications__CToastNotification_IInspectableVtbl click_vtbl = {
    click_query, click_add, click_release, click_invoke};

// Joins the thread's apartment, whatever its kind; `leave` balances a successful `enter`.
static bool enter(void) {
    HRESULT hr = RoInitialize(RO_INIT_SINGLETHREADED);
    if (hr == RPC_E_CHANGED_MODE) hr = RoInitialize(RO_INIT_MULTITHREADED);
    return SUCCEEDED(hr);
}
static void leave(void) { RoUninitialize(); }

static HSTRING text(const uint8_t *utf8, size_t len) {
    if (!len || len > 1 << 20) return NULL;
    wchar_t *wide = malloc(len * sizeof *wide);
    if (!wide) return NULL;
    int n = MultiByteToWideChar(CP_UTF8, 0, (const char *)utf8, (int)len, wide, (int)len);
    HSTRING out = NULL;
    if (n > 0 && FAILED(WindowsCreateString(wide, (UINT32)n, &out))) out = NULL;
    free(wide);
    return out;
}

static HSTRING literal(const wchar_t *value) {
    HSTRING out = NULL;
    return SUCCEEDED(WindowsCreateString(value, (UINT32)wcslen(value), &out)) ? out : NULL;
}

static void *factory(const wchar_t *class_name, const GUID *iid) {
    HSTRING name = literal(class_name);
    void *out = NULL;
    if (FAILED(RoGetActivationFactory(name, iid, &out))) out = NULL;
    WindowsDeleteString(name);
    return out;
}

static Xml *load_xml(const uint8_t *xml, size_t len) {
    HSTRING name = literal(L"Windows.Data.Xml.Dom.XmlDocument"), source = text(xml, len);
    IInspectable *object = NULL;
    XmlIo *io = NULL;
    Xml *document = NULL;
    if (source && SUCCEEDED(RoActivateInstance(name, &object)) &&
        SUCCEEDED(IInspectable_QueryInterface(object, &iid_xml_io, (void **)&io)) &&
        SUCCEEDED(io->lpVtbl->LoadXml(io, source)))
        IInspectable_QueryInterface(object, &iid_xml, (void **)&document);
    if (io) io->lpVtbl->Release(io);
    if (object) IInspectable_Release(object);
    WindowsDeleteString(source);
    WindowsDeleteString(name);
    return document;
}

bool cnh_toast_xml_loads(const uint8_t *xml, size_t len) {
    if (!enter()) return false;
    Xml *document = load_xml(xml, len);
    if (document) document->lpVtbl->Release(document);
    leave();
    return document != NULL;
}

// Registers the sender and names this process after it: an unpackaged app may not toast otherwise.
bool cnh_toast_register(const uint8_t *identity, size_t len) {
    wchar_t id[160] = {0}, key[220] = L"Software\\Classes\\AppUserModelId\\";
    int n = len && len < 160 ? MultiByteToWideChar(CP_UTF8, 0, (const char *)identity, (int)len, id, 159) : 0;
    if (!n) return false;
    wcscat_s(key, 220, id);
    static const wchar_t display[] = L"CodeNomad";
    return RegSetKeyValueW(HKEY_CURRENT_USER, key, L"DisplayName", REG_SZ, display, sizeof display) == ERROR_SUCCESS &&
           SUCCEEDED(SetCurrentProcessExplicitAppUserModelID(id));
}

static Notifier *notifier_for(const uint8_t *identity, size_t len) {
    Manager *manager = factory(L"Windows.UI.Notifications.ToastNotificationManager", &iid_manager);
    HSTRING id = text(identity, len);
    Notifier *notifier = NULL;
    if (manager && id && FAILED(manager->lpVtbl->CreateToastNotifierWithId(manager, id, &notifier))) notifier = NULL;
    WindowsDeleteString(id);
    if (manager) manager->lpVtbl->Release(manager);
    return notifier;
}

// 1 allowed, 0 turned off, -1 unknown failure.
static int32_t setting(Notifier *notifier) {
    __x_ABI_CWindows_CUI_CNotifications_CNotificationSetting value;
    HRESULT hr = notifier->lpVtbl->get_Setting(notifier, &value);
    // A registered sender can lack a settings entry until its first toast.
    if (hr == HRESULT_FROM_WIN32(ERROR_NOT_FOUND)) return 1;
    return FAILED(hr) ? -1 : value == NotificationSetting_Enabled;
}

int32_t cnh_toast_enabled(const uint8_t *identity, size_t len) {
    if (!enter()) return -1;
    Notifier *notifier = notifier_for(identity, len);
    int32_t out = notifier ? setting(notifier) : -1;
    if (notifier) notifier->lpVtbl->Release(notifier);
    leave();
    return out;
}

typedef struct {
    Notifier *notifier;
    Toast *toast;
    EventRegistrationToken token;
} Shown;

// The handle keeps the click handler alive; 0 when nothing was shown. `quiet` skips the popup.
uint64_t cnh_toast_show(const uint8_t *identity, size_t identity_len, const uint8_t *xml, size_t len, uint64_t id,
                        bool quiet) {
    if (!enter()) return 0;
    Shown *shown = calloc(1, sizeof *shown);
    Click *click = calloc(1, sizeof *click);
    Factory *toasts = factory(L"Windows.UI.Notifications.ToastNotification", &iid_factory);
    Xml *document = load_xml(xml, len);
    bool ok = false;
    if (shown && click && toasts && document && (shown->notifier = notifier_for(identity, identity_len)) &&
        setting(shown->notifier) == 1 && SUCCEEDED(toasts->lpVtbl->CreateToastNotification(toasts, document, &shown->toast))) {
        click->iface.lpVtbl = &click_vtbl;
        click->refs = 1;
        click->id = id;
        Toast2 *extra = NULL;
        if (quiet && SUCCEEDED(shown->toast->lpVtbl->QueryInterface(shown->toast, &iid_toast2, (void **)&extra))) {
            extra->lpVtbl->put_SuppressPopup(extra, TRUE);
            extra->lpVtbl->Release(extra);
        }
        ok = SUCCEEDED(shown->toast->lpVtbl->add_Activated(shown->toast, &click->iface, &shown->token)) &&
             SUCCEEDED(shown->notifier->lpVtbl->Show(shown->notifier, shown->toast));
    }
    if (click) {
        if (click->iface.lpVtbl) click_release(&click->iface);
        else free(click);
    }
    if (document) document->lpVtbl->Release(document);
    if (toasts) toasts->lpVtbl->Release(toasts);
    if (ok) return (uint64_t)(uintptr_t)shown;  // the apartment stays entered until `hide`
    if (shown && shown->toast) shown->toast->lpVtbl->Release(shown->toast);
    if (shown && shown->notifier) shown->notifier->lpVtbl->Release(shown->notifier);
    free(shown);
    leave();
    return 0;
}

// Call on the thread that showed it.
void cnh_toast_hide(uint64_t handle) {
    Shown *shown = (Shown *)(uintptr_t)handle;
    shown->toast->lpVtbl->remove_Activated(shown->toast, shown->token);
    shown->notifier->lpVtbl->Hide(shown->notifier, shown->toast);
    shown->toast->lpVtbl->Release(shown->toast);
    shown->notifier->lpVtbl->Release(shown->notifier);
    free(shown);
    leave();
}

// The id of a clicked toast, waiting up to `wait_ms` (UINT32_MAX: until one comes, or `cnh_toast_stop`).
bool cnh_toast_click(uint64_t *id, uint32_t wait_ms) {
    AcquireSRWLockExclusive(&click_lock);
    if (!click_count && wait_ms && !closing) SleepConditionVariableSRW(&clicked, &click_lock, wait_ms, 0);
    bool any = click_count > 0;
    if (any) {
        *id = clicks[0];
        memmove(clicks, clicks + 1, --click_count * sizeof *clicks);
    }
    ReleaseSRWLockExclusive(&click_lock);
    return any;
}

void cnh_toast_stop(void) {
    AcquireSRWLockExclusive(&click_lock);
    closing = true;
    ReleaseSRWLockExclusive(&click_lock);
    WakeAllConditionVariable(&clicked);
}

// Removes the sender's toasts from the notification centre, which keeps them after it goes. COM
// stays up for the process: a factory must not outlive the apartment it came from.
void cnh_toast_clear_history(const uint8_t *identity, size_t len) {
    CO_MTA_USAGE_COOKIE cookie;
    static atomic_bool kept;
    if (!atomic_exchange(&kept, true)) CoIncrementMTAUsage(&cookie);
    if (!enter()) return;
    __x_ABI_CWindows_CUI_CNotifications_CIToastNotificationManagerStatics2 *manager =
        factory(L"Windows.UI.Notifications.ToastNotificationManager", &iid_manager2);
    __x_ABI_CWindows_CUI_CNotifications_CIToastNotificationHistory *history = NULL;
    HSTRING id = text(identity, len);
    if (manager && id && SUCCEEDED(manager->lpVtbl->get_History(manager, &history)))
        history->lpVtbl->ClearWithId(history, id);
    if (history) history->lpVtbl->Release(history);
    if (manager) manager->lpVtbl->Release(manager);
    WindowsDeleteString(id);
    leave();
}

#else
bool cnh_toast_xml_loads(const uint8_t *xml, size_t len) { return (void)xml, (void)len, false; }
bool cnh_toast_register(const uint8_t *identity, size_t len) { return (void)identity, (void)len, false; }
int32_t cnh_toast_enabled(const uint8_t *identity, size_t len) { return (void)identity, (void)len, -1; }
uint64_t cnh_toast_show(const uint8_t *identity, size_t identity_len, const uint8_t *xml, size_t len, uint64_t id,
                        bool quiet) {
    return (void)identity, (void)identity_len, (void)xml, (void)len, (void)id, (void)quiet, 0;
}
void cnh_toast_hide(uint64_t handle) { (void)handle; }
void cnh_toast_clear_history(const uint8_t *identity, size_t len) { (void)identity, (void)len; }
bool cnh_toast_click(uint64_t *id, uint32_t wait_ms) { return (void)id, (void)wait_ms, false; }

void cnh_toast_stop(void) {}
#endif
