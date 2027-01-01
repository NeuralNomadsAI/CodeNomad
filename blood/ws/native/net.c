// What Blood's network services lack: name resolution that can be given up, a socket's peer, this computer's addresses.
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#ifndef _WIN32_WINNT
#define _WIN32_WINNT 0x0A00
#endif
#include <winsock2.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include <windows.h>
#else
#define _GNU_SOURCE
#define _DARWIN_C_SOURCE
#include <arpa/inet.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <netdb.h>
#include <netinet/in.h>
#include <pthread.h>
#include <sys/socket.h>
#endif
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// The numeric form, without a scope: link-local addresses are never dialed or announced with one.
static bool text_of(const struct sockaddr *a, char out[INET6_ADDRSTRLEN]) {
    const void *raw;
    if (a->sa_family == AF_INET) raw = &((const struct sockaddr_in *)a)->sin_addr;
    else if (a->sa_family == AF_INET6) raw = &((const struct sockaddr_in6 *)a)->sin6_addr;
    else return false;
    return inet_ntop(a->sa_family, raw, out, INET6_ADDRSTRLEN) != NULL;
}

// Adds a line when it fits whole.
static size_t add(uint8_t *out, size_t cap, size_t at, const char *line) {
    size_t n = strlen(line);
    if (at + n + 1 > cap) return at;
    memcpy(out + at, line, n);
    out[at + n] = '\n';
    return at + n + 1;
}

// Shared by the caller and the resolving thread; the last to leave frees it.
struct lookup {
    atomic_int holders;
    atomic_bool done;
    char host[256];
    uint8_t found[4096];
    size_t len;
};

static void leave(struct lookup *l) {
    if (atomic_fetch_sub(&l->holders, 1) == 1) free(l);
}

static void resolve(struct lookup *l) {
    struct addrinfo hints = {0}, *head = NULL;
    hints.ai_socktype = SOCK_STREAM;
    if (getaddrinfo(l->host, NULL, &hints, &head) == 0) {
        for (struct addrinfo *a = head; a; a = a->ai_next) {
            char line[INET6_ADDRSTRLEN];
            if (a->ai_addr && text_of(a->ai_addr, line)) l->len = add(l->found, sizeof l->found, l->len, line);
        }
        freeaddrinfo(head);
    }
    atomic_store(&l->done, true);
    leave(l);
}

#ifdef _WIN32
static DWORD WINAPI run(void *l) {
    WSADATA data;
    bool up = WSAStartup(MAKEWORD(2, 2), &data) == 0;
    resolve(l);
    if (up) WSACleanup();
    return 0;
}
static bool start(struct lookup *l) {
    HANDLE t = CreateThread(NULL, 0, run, l, 0, NULL);
    if (t) CloseHandle(t);
    return t != NULL;
}
#else
static void *run(void *l) {
    resolve(l);
    return NULL;
}
static bool start(struct lookup *l) {
    pthread_t t;
    pthread_attr_t detached;
    if (pthread_attr_init(&detached)) return false;
    pthread_attr_setdetachstate(&detached, PTHREAD_CREATE_DETACHED);
    bool ok = pthread_create(&t, &detached, run, l) == 0;
    pthread_attr_destroy(&detached);
    return ok;
}
#endif

// 0 when it cannot start. Every other value goes to cn_net_lookup_end.
uint64_t cn_net_lookup(const uint8_t *host, size_t len) {
    if (len == 0 || len >= 256 || memchr(host, 0, len)) return 0;
    struct lookup *l = calloc(1, sizeof *l);
    if (!l) return 0;
    memcpy(l->host, host, len);
    atomic_init(&l->holders, 2);
    atomic_init(&l->done, false);
    if (start(l)) return (uint64_t)(uintptr_t)l;
    free(l);
    return 0;
}

// The addresses, one per line; -1 while it is not over.
int64_t cn_net_lookup_found(uint64_t id, uint8_t *out, size_t cap) {
    struct lookup *l = (struct lookup *)(uintptr_t)id;
    if (!atomic_load(&l->done)) return -1;
    size_t n = l->len < cap ? l->len : cap;
    memcpy(out, l->found, n);
    return (int64_t)n;
}

void cn_net_lookup_end(uint64_t id) { leave((struct lookup *)(uintptr_t)id); }

// The address a connected socket talks to; 0 when it has none. Not for Windows, where `fd` is no SOCKET.
int64_t cn_net_peer(int32_t fd, uint8_t *out, size_t cap) {
#ifdef _WIN32
    (void)fd, (void)out, (void)cap;
    return 0;
#else
    struct sockaddr_storage a;
    socklen_t n = sizeof a;
    char line[INET6_ADDRSTRLEN];
    if (getpeername(fd, (struct sockaddr *)&a, &n) || !text_of((struct sockaddr *)&a, line) || strlen(line) > cap) return 0;
    memcpy(out, line, strlen(line));
    return (int64_t)strlen(line);
#endif
}

static size_t card(uint8_t *out, size_t cap, size_t at, bool internal, const struct sockaddr *a) {
    char ip[INET6_ADDRSTRLEN], line[INET6_ADDRSTRLEN + 2];
    if (!text_of(a, ip)) return at;
    snprintf(line, sizeof line, "%d%s", internal, ip);
    return add(out, cap, at, line);
}

// The addresses of the interfaces in use, one per line, after a 1 for a loopback one and a 0 for the others.
int64_t cn_net_interfaces(uint8_t *out, size_t cap) {
    size_t at = 0;
#ifdef _WIN32
    ULONG flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_FRIENDLY_NAME;
    ULONG size = 16 * 1024, got = ERROR_BUFFER_OVERFLOW;
    IP_ADAPTER_ADDRESSES *head = NULL;
    for (int i = 0; i < 4 && got == ERROR_BUFFER_OVERFLOW; i++) {
        free(head);
        head = malloc(size);
        if (!head) return 0;
        got = GetAdaptersAddresses(AF_UNSPEC, flags, NULL, head, &size);
    }
    for (IP_ADAPTER_ADDRESSES *a = got == ERROR_SUCCESS ? head : NULL; a; a = a->Next) {
        if (a->OperStatus != IfOperStatusUp) continue;
        for (IP_ADAPTER_UNICAST_ADDRESS *u = a->FirstUnicastAddress; u; u = u->Next)
            at = card(out, cap, at, a->IfType == IF_TYPE_SOFTWARE_LOOPBACK, u->Address.lpSockaddr);
    }
    free(head);
#else
    struct ifaddrs *head = NULL;
    if (getifaddrs(&head)) return 0;
    for (struct ifaddrs *a = head; a; a = a->ifa_next) {
        if (a->ifa_addr && a->ifa_flags & IFF_UP && a->ifa_flags & IFF_RUNNING)
            at = card(out, cap, at, (a->ifa_flags & IFF_LOOPBACK) != 0, a->ifa_addr);
    }
    freeifaddrs(head);
#endif
    return (int64_t)at;
}
