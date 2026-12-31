// The addresses of this computer's active network interfaces, which Blood's std gives for IPv4 only and
// without saying which interface is internal.
#include <stdint.h>
#include <string.h>

// Each address takes 18 bytes: 1 for IPv6, 1 for a loopback interface, then the address in network order.
enum { ENTRY = 18 };

static int64_t put(uint8_t *out, uint64_t len, int64_t n, int v6, int internal, const void *address) {
    if ((uint64_t)(n + 1) * ENTRY > len) return n;
    uint8_t *at = out + n * ENTRY;
    memset(at, 0, ENTRY);
    at[0] = v6 != 0;
    at[1] = internal != 0;
    memcpy(at + 2, address, v6 ? 16 : 4);
    return n + 1;
}

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#include <iphlpapi.h>
#include <stdlib.h>

int64_t cn_interfaces(uint8_t *out, uint64_t len) {
    ULONG flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_FRIENDLY_NAME;
    ULONG size = 16 * 1024;
    IP_ADAPTER_ADDRESSES *all = NULL;
    for (int i = 0; i < 4; i++) {
        free(all);
        all = malloc(size);
        if (!all) return 0;
        ULONG status = GetAdaptersAddresses(AF_UNSPEC, flags, NULL, all, &size);
        if (status == ERROR_SUCCESS) break;
        if (status != ERROR_BUFFER_OVERFLOW || i == 3) { free(all); return 0; }
    }
    int64_t n = 0;
    for (IP_ADAPTER_ADDRESSES *a = all; a; a = a->Next) {
        if (a->OperStatus != IfOperStatusUp) continue;
        int internal = a->IfType == IF_TYPE_SOFTWARE_LOOPBACK;
        for (IP_ADAPTER_UNICAST_ADDRESS *u = a->FirstUnicastAddress; u; u = u->Next) {
            const SOCKADDR *s = u->Address.lpSockaddr;
            if (!s) continue;
            if (s->sa_family == AF_INET) n = put(out, len, n, 0, internal, &((const SOCKADDR_IN *)s)->sin_addr);
            if (s->sa_family == AF_INET6) n = put(out, len, n, 1, internal, &((const SOCKADDR_IN6 *)s)->sin6_addr);
        }
    }
    free(all);
    return n;
}
typedef int Length;
typedef SOCKET Socket;
#else
#include <ifaddrs.h>
#include <net/if.h>
#include <netinet/in.h>
#include <sys/socket.h>

int64_t cn_interfaces(uint8_t *out, uint64_t len) {
    struct ifaddrs *all = NULL;
    if (getifaddrs(&all) != 0) return 0;
    int64_t n = 0;
    for (struct ifaddrs *a = all; a; a = a->ifa_next) {
        if (!(a->ifa_flags & IFF_UP) || !(a->ifa_flags & IFF_RUNNING) || !a->ifa_addr) continue;
        int internal = (a->ifa_flags & IFF_LOOPBACK) != 0;
        if (a->ifa_addr->sa_family == AF_INET) n = put(out, len, n, 0, internal, &((struct sockaddr_in *)a->ifa_addr)->sin_addr);
        if (a->ifa_addr->sa_family == AF_INET6) n = put(out, len, n, 1, internal, &((struct sockaddr_in6 *)a->ifa_addr)->sin6_addr);
    }
    freeifaddrs(all);
    return n;
}
typedef socklen_t Length;
typedef int Socket;
#endif

// The other end of a connected socket, as 16 bytes; IPv4 as `put` writes it. 0 when it cannot be told.
int32_t cn_peer(int32_t fd, uint8_t *out, uint64_t len) {
    struct sockaddr_storage peer;
    Length size = sizeof peer;
    if (len < 16 || getpeername((Socket)fd, (struct sockaddr *)&peer, &size) != 0) return 0;
    memset(out, 0, 16);
    if (peer.ss_family == AF_INET) memcpy(out, &((struct sockaddr_in *)&peer)->sin_addr, 4);
    else if (peer.ss_family == AF_INET6) memcpy(out, &((struct sockaddr_in6 *)&peer)->sin6_addr, 16);
    else return 0;
    return 1;
}
