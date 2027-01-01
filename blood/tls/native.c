// AWS-LC for cn.tls: digests and keys, the certificates this machine issues, and TLS 1.2 and 1.3
// over memory. Nothing here opens a socket or a file, and no slice is kept after a call returns.
// `OPENSSL_free`, and so every AWS-LC object, wipes what it frees: keys need nothing more.
#include <openssl/aead.h>
#include <openssl/asn1.h>
#include <openssl/bio.h>
#include <openssl/bn.h>
#include <openssl/bytestring.h>
#include <openssl/curve25519.h>
#include <openssl/ec_key.h>
#include <openssl/ecdh.h>
#include <openssl/ecdsa.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/hkdf.h>
#include <openssl/hmac.h>
#include <openssl/mem.h>
#include <openssl/nid.h>
#include <openssl/pem.h>
#include <openssl/rand.h>
#include <openssl/rsa.h>
#include <openssl/sha.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>
#include <openssl/x509v3.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#if !defined(OPENSSL_IS_AWSLC) || defined(OPENSSL_NO_THREADS)
#error "cn.tls needs AWS-LC with threads"
#endif

// Digests, random numbers and symmetric keys

void cn_tls_sha256(const uint8_t *data, size_t len, uint8_t *out, size_t out_len) {
    if (out_len == SHA256_DIGEST_LENGTH) SHA256(data, len, out);
}

bool cn_tls_hmac_sha256(const uint8_t *key, size_t key_len, const uint8_t *data, size_t len, uint8_t *out,
                        size_t out_len) {
    unsigned n = 0;
    return out_len == SHA256_DIGEST_LENGTH && HMAC(EVP_sha256(), key, key_len, data, len, out, &n);
}

bool cn_tls_random(uint8_t *out, size_t len) { return RAND_bytes(out, len) == 1; }

bool cn_tls_equal(const uint8_t *a, size_t a_len, const uint8_t *b, size_t b_len) {
    return a_len == b_len && CRYPTO_memcmp(a, b, a_len) == 0;
}

bool cn_tls_scrypt(const uint8_t *password, size_t password_len, const uint8_t *salt, size_t salt_len, uint64_t n,
                   uint64_t r, uint64_t p, uint8_t *out, size_t out_len) {
    bool ok = EVP_PBE_scrypt((const char *)password, password_len, salt, salt_len, n, r, p, (size_t)1 << 30, out,
                             out_len) == 1;
    ERR_clear_error();
    return ok;
}

bool cn_tls_hkdf_sha256(const uint8_t *secret, size_t secret_len, const uint8_t *salt, size_t salt_len,
                        const uint8_t *info, size_t info_len, uint8_t *out, size_t out_len) {
    bool ok = HKDF(out, out_len, EVP_sha256(), secret, secret_len, salt, salt_len, info, info_len) == 1;
    ERR_clear_error();
    return ok;
}

// `out` holds the text and its 16-byte tag.
bool cn_tls_aes128gcm_seal(const uint8_t *key, size_t key_len, const uint8_t *nonce, size_t nonce_len,
                           const uint8_t *text, size_t len, uint8_t *out, size_t out_len) {
    EVP_AEAD_CTX ctx;
    EVP_AEAD_CTX_zero(&ctx);
    size_t wrote = 0;
    bool ok = key_len == 16 && nonce_len == 12 && out_len == len + 16 &&
              EVP_AEAD_CTX_init(&ctx, EVP_aead_aes_128_gcm(), key, key_len, 16, NULL) &&
              EVP_AEAD_CTX_seal(&ctx, out, &wrote, out_len, nonce, nonce_len, text, len, NULL, 0) && wrote == out_len;
    EVP_AEAD_CTX_cleanup(&ctx);
    ERR_clear_error();
    return ok;
}

bool cn_tls_ed25519_verify(const uint8_t *key, size_t key_len, const uint8_t *message, size_t len,
                           const uint8_t *signature, size_t signature_len) {
    bool ok = key_len == 32 && signature_len == 64 && ED25519_verify(message, len, signature, key) == 1;
    ERR_clear_error();
    return ok;
}

// P-256 keys as PKCS#8

static int64_t fit(const uint8_t *data, size_t len, uint8_t *out, size_t cap) {
    if (len > cap) return -1;
    memcpy(out, data, len);
    return (int64_t)len;
}

static EC_KEY *p256_in(const uint8_t *der, size_t len) {
    CBS cbs;
    CBS_init(&cbs, der, len);
    EVP_PKEY *key = EVP_parse_private_key(&cbs);
    EC_KEY *ec = key && CBS_len(&cbs) == 0 ? EVP_PKEY_get1_EC_KEY(key) : NULL;
    EVP_PKEY_free(key);
    if (ec && EC_GROUP_get_curve_name(EC_KEY_get0_group(ec)) != NID_X9_62_prime256v1) {
        EC_KEY_free(ec);
        ec = NULL;
    }
    return ec;
}

int64_t cn_tls_p256_new(uint8_t *out, size_t cap) {
    EC_KEY *ec = EC_KEY_new_by_curve_name(NID_X9_62_prime256v1);
    EVP_PKEY *key = EVP_PKEY_new();
    CBB cbb;
    uint8_t *der = NULL;
    size_t len = 0;
    int64_t n = -1;
    if (CBB_init(&cbb, 160)) {
        if (ec && key && EC_KEY_generate_key(ec) && EVP_PKEY_set1_EC_KEY(key, ec) &&
            EVP_marshal_private_key(&cbb, key) && CBB_finish(&cbb, &der, &len))
            n = fit(der, len, out, cap);
        else
            CBB_cleanup(&cbb);
    }
    OPENSSL_free(der);
    EVP_PKEY_free(key);
    EC_KEY_free(ec);
    ERR_clear_error();
    return n;
}

// The uncompressed point, 65 bytes.
bool cn_tls_p256_public(const uint8_t *der, size_t len, uint8_t *out, size_t cap) {
    EC_KEY *ec = p256_in(der, len);
    bool ok = ec && EC_POINT_point2oct(EC_KEY_get0_group(ec), EC_KEY_get0_public_key(ec), POINT_CONVERSION_UNCOMPRESSED,
                                       out, cap, NULL) == 65;
    EC_KEY_free(ec);
    ERR_clear_error();
    return ok;
}

// ECDSA with SHA-256; `out` is r then s, 64 bytes.
bool cn_tls_p256_sign(const uint8_t *der, size_t der_len, const uint8_t *message, size_t len, uint8_t *out,
                      size_t cap) {
    uint8_t digest[SHA256_DIGEST_LENGTH];
    SHA256(message, len, digest);
    EC_KEY *ec = p256_in(der, der_len);
    ECDSA_SIG *sig = ec ? ECDSA_do_sign(digest, sizeof digest, ec) : NULL;
    bool ok = sig && cap == 64 && BN_bn2bin_padded(out, 32, ECDSA_SIG_get0_r(sig)) &&
              BN_bn2bin_padded(out + 32, 32, ECDSA_SIG_get0_s(sig));
    ECDSA_SIG_free(sig);
    EC_KEY_free(ec);
    ERR_clear_error();
    return ok;
}

// Uncompressed only, as `ring`: AWS-LC also reads the hybrid form, which has the same length.
static EC_POINT *point_in(const EC_GROUP *group, const uint8_t *point, size_t len) {
    EC_POINT *p = len == 65 && point[0] == POINT_CONVERSION_UNCOMPRESSED ? EC_POINT_new(group) : NULL;
    if (p && !EC_POINT_oct2point(group, p, point, len, NULL)) {
        EC_POINT_free(p);
        p = NULL;
    }
    return p;
}

bool cn_tls_p256_verify(const uint8_t *point, size_t point_len, const uint8_t *message, size_t len,
                        const uint8_t *signature, size_t signature_len) {
    uint8_t digest[SHA256_DIGEST_LENGTH];
    SHA256(message, len, digest);
    EC_KEY *ec = EC_KEY_new_by_curve_name(NID_X9_62_prime256v1);
    EC_POINT *p = ec ? point_in(EC_KEY_get0_group(ec), point, point_len) : NULL;
    ECDSA_SIG *sig = ECDSA_SIG_new();
    BIGNUM *r = signature_len == 64 ? BN_bin2bn(signature, 32, NULL) : NULL;
    BIGNUM *s = signature_len == 64 ? BN_bin2bn(signature + 32, 32, NULL) : NULL;
    bool ok = p && sig && r && s && EC_KEY_set_public_key(ec, p) && ECDSA_SIG_set0(sig, r, s);
    if (ok) {
        r = s = NULL;
        ok = ECDSA_do_verify(digest, sizeof digest, sig, ec) == 1;
    }
    BN_free(r);
    BN_free(s);
    ECDSA_SIG_free(sig);
    EC_POINT_free(p);
    EC_KEY_free(ec);
    ERR_clear_error();
    return ok;
}

// ECDH; false for a point off the curve.
bool cn_tls_p256_shared(const uint8_t *der, size_t der_len, const uint8_t *point, size_t point_len, uint8_t *out,
                        size_t cap) {
    EC_KEY *ec = p256_in(der, der_len);
    EC_POINT *p = ec ? point_in(EC_KEY_get0_group(ec), point, point_len) : NULL;
    bool ok = p && cap == 32 && ECDH_compute_key(out, 32, p, ec, NULL) == 32;
    EC_POINT_free(p);
    EC_KEY_free(ec);
    ERR_clear_error();
    return ok;
}

// Private keys and certificates as PEM

static int no_password(char *buf, int size, int rwflag, void *u) {
    (void)buf, (void)size, (void)rwflag, (void)u;
    return -1;
}

static BIO *bio_of(const uint8_t *data, size_t len) {
    return len <= INT32_MAX ? BIO_new_mem_buf(data, (ossl_ssize_t)len) : NULL;
}

static EVP_PKEY *key_in(const uint8_t *pem, size_t len) {
    BIO *in = bio_of(pem, len);
    EVP_PKEY *key = in ? PEM_read_bio_PrivateKey(in, NULL, no_password, NULL) : NULL;
    BIO_free(in);
    return key;
}

static X509 *next_cert(BIO *in) { return in ? PEM_read_bio_X509(in, NULL, no_password, NULL) : NULL; }

static X509 *cert_in(const uint8_t *pem, size_t len) {
    BIO *in = bio_of(pem, len);
    X509 *cert = next_cert(in);
    BIO_free(in);
    return cert;
}

static int64_t give(BIO *from, uint8_t *out, size_t cap) {
    const uint8_t *data = NULL;
    size_t len = 0;
    return from && BIO_mem_contents(from, &data, &len) ? fit(data, len, out, cap) : -1;
}

// RSA-2048 as `RSA PRIVATE KEY`, the only kind the reference's `node-forge` reads.
int64_t cn_tls_key_new(uint8_t *out, size_t cap) {
    RSA *rsa = RSA_new();
    BIGNUM *e = BN_new();
    BIO *pem = BIO_new(BIO_s_mem());
    int64_t n = -1;
    if (rsa && e && pem && BN_set_word(e, RSA_F4) && RSA_generate_key_ex(rsa, 2048, e, NULL) &&
        PEM_write_bio_RSAPrivateKey(pem, rsa, NULL, NULL, 0, NULL, NULL))
        n = give(pem, out, cap);
    BIO_free(pem);
    BN_free(e);
    RSA_free(rsa);
    ERR_clear_error();
    return n;
}

static bool digest_of(uint8_t *der, int len, uint8_t out[SHA256_DIGEST_LENGTH]) {
    if (len > 0) SHA256(der, (size_t)len, out);
    OPENSSL_free(der);
    return len > 0;
}

// The SHA-256 of a private key's public half (SubjectPublicKeyInfo); false when `pem` holds none.
bool cn_tls_key_id(const uint8_t *pem, size_t len, uint8_t *out, size_t cap) {
    EVP_PKEY *key = key_in(pem, len);
    uint8_t *der = NULL;
    int der_len = key && cap == SHA256_DIGEST_LENGTH ? i2d_PUBKEY(key, &der) : 0;
    bool ok = digest_of(der, der_len, out);
    EVP_PKEY_free(key);
    ERR_clear_error();
    return ok;
}

static bool cert_key_id(X509 *cert, uint8_t out[SHA256_DIGEST_LENGTH]) {
    uint8_t *der = NULL;
    int len = i2d_X509_PUBKEY(X509_get_X509_PUBKEY(cert), &der);
    return digest_of(der, len, out);
}

// The first certificate of `pem`: its SHA-256 then its key's in `ids`, and flags: 1 read, 2 a
// positive serial, 4 a name spelled as a PrintableString.
uint32_t cn_tls_cert(const uint8_t *pem, size_t len, uint8_t *ids, size_t cap, int64_t *from, int64_t *to) {
    X509 *cert = cert_in(pem, len);
    uint8_t *der = NULL;
    uint32_t flags = 0;
    int der_len = cert && cap == 64 ? i2d_X509(cert, &der) : 0;
    if (digest_of(der, der_len, ids) && cert_key_id(cert, ids + 32) &&
        ASN1_TIME_to_posix(X509_get0_notBefore(cert), from) && ASN1_TIME_to_posix(X509_get0_notAfter(cert), to)) {
        flags = 1;
        BIGNUM *serial = ASN1_INTEGER_to_BN(X509_get0_serialNumber(cert), NULL);
        if (serial && !BN_is_negative(serial) && !BN_is_zero(serial)) flags |= 2;
        BN_free(serial);
        X509_NAME *name = X509_get_subject_name(cert);
        int at = X509_NAME_get_index_by_NID(name, NID_commonName, -1);
        if (at >= 0 &&
            ASN1_STRING_type(X509_NAME_ENTRY_get_data(X509_NAME_get_entry(name, at))) == V_ASN1_PRINTABLESTRING)
            flags |= 4;
    }
    X509_free(cert);
    ERR_clear_error();
    return flags;
}

// NULL when empty: an empty slice may have no address, and an empty name checks nothing.
static char *text_of(const uint8_t *data, size_t len) {
    return len == 0 || memchr(data, 0, len) ? NULL : OPENSSL_strndup((const char *)data, len);
}

// Whether the first certificate of `pem` is for `name`, itself and not through a wildcard.
bool cn_tls_cert_names(const uint8_t *pem, size_t pem_len, const uint8_t *name, size_t len) {
    X509 *cert = cert_in(pem, pem_len);
    char *text = text_of(name, len);
    ASN1_OCTET_STRING *ip = text ? a2i_IPADDRESS(text) : NULL;
    GENERAL_NAMES *names = cert ? X509_get_ext_d2i(cert, NID_subject_alt_name, NULL, NULL) : NULL;
    bool found = false;
    for (size_t i = 0; text && names && !found && i < sk_GENERAL_NAME_num(names); i++) {
        const GENERAL_NAME *g = sk_GENERAL_NAME_value(names, i);
        if (g->type == GEN_DNS)
            found = (size_t)ASN1_STRING_length(g->d.dNSName) == len &&
                    OPENSSL_strncasecmp((const char *)ASN1_STRING_get0_data(g->d.dNSName), text, len) == 0;
        else if (g->type == GEN_IPADD)
            found = ip && ASN1_OCTET_STRING_cmp(g->d.iPAddress, ip) == 0;
    }
    GENERAL_NAMES_free(names);
    ASN1_OCTET_STRING_free(ip);
    OPENSSL_free(text);
    X509_free(cert);
    ERR_clear_error();
    return found;
}

static bool add_usage(X509 *cert, const int *bits, size_t n) {
    ASN1_BIT_STRING *usage = ASN1_BIT_STRING_new();
    bool ok = usage != NULL;
    for (size_t i = 0; ok && i < n; i++) ok = ASN1_BIT_STRING_set_bit(usage, bits[i], 1);
    ok = ok && X509_add1_ext_i2d(cert, NID_key_usage, usage, 1, 0) == 1;
    ASN1_BIT_STRING_free(usage);
    return ok;
}

static bool add_constraints(X509 *cert, bool authority) {
    BASIC_CONSTRAINTS *limits = BASIC_CONSTRAINTS_new();
    if (limits) limits->ca = authority ? ASN1_BOOLEAN_TRUE : ASN1_BOOLEAN_FALSE;
    bool ok = limits && X509_add1_ext_i2d(cert, NID_basic_constraints, limits, 1, 0) == 1;
    BASIC_CONSTRAINTS_free(limits);
    return ok;
}

static bool add_key_id(X509 *cert) {
    uint8_t id[SHA256_DIGEST_LENGTH];
    ASN1_OCTET_STRING *value = ASN1_OCTET_STRING_new();
    bool ok = value && cert_key_id(cert, id) && ASN1_OCTET_STRING_set(value, id, 20) &&
              X509_add1_ext_i2d(cert, NID_subject_key_identifier, value, 0, 0) == 1;
    ASN1_OCTET_STRING_free(value);
    return ok;
}

static bool add_server_auth(X509 *cert) {
    EXTENDED_KEY_USAGE *usage = EXTENDED_KEY_USAGE_new();
    ASN1_OBJECT *server = OBJ_nid2obj(NID_server_auth);
    bool ok = usage && server && sk_ASN1_OBJECT_push(usage, server) &&
              X509_add1_ext_i2d(cert, NID_ext_key_usage, usage, 0, 0) == 1;
    EXTENDED_KEY_USAGE_free(usage);
    return ok;
}

static bool push_name(GENERAL_NAMES *names, const uint8_t *text, size_t len) {
    char *name = text_of(text, len);
    GENERAL_NAME *entry = GENERAL_NAME_new();
    ASN1_STRING *value = name ? a2i_IPADDRESS(name) : NULL;
    int type = value ? GEN_IPADD : GEN_DNS;
    ERR_clear_error();
    if (name && !value) {
        value = ASN1_IA5STRING_new();
        bool plain = true;
        for (size_t i = 0; i < len; i++) plain = plain && text[i] < 128;
        if (value && (!plain || !ASN1_STRING_set(value, name, (ossl_ssize_t)len))) {
            ASN1_STRING_free(value);
            value = NULL;
        }
    }
    OPENSSL_free(name);
    if (entry && value) {
        GENERAL_NAME_set0_value(entry, type, value);
        if (sk_GENERAL_NAME_push(names, entry)) return true;
        value = NULL; // Freed with `entry`.
    }
    ASN1_STRING_free(value);
    GENERAL_NAME_free(entry);
    return false;
}

// `names`: separated by 0xff, which no text holds.
static bool add_names(X509 *cert, const uint8_t *names, size_t len) {
    GENERAL_NAMES *all = GENERAL_NAMES_new();
    bool ok = all != NULL;
    for (size_t at = 0; ok && at < len;) {
        const uint8_t *end = memchr(names + at, 0xff, len - at);
        size_t n = end ? (size_t)(end - names) - at : len - at;
        ok = push_name(all, names + at, n);
        at += n + 1;
    }
    ok = ok && X509_add1_ext_i2d(cert, NID_subject_alt_name, all, 0, 0) == 1;
    GENERAL_NAMES_free(all);
    return ok;
}

// Signs a certificate for `key`: the authority itself when `issuer` is empty, otherwise a server's.
int64_t cn_tls_issue(const uint8_t *key, size_t key_len, const uint8_t *issuer, size_t issuer_len,
                     const uint8_t *issuer_key, size_t issuer_key_len, const uint8_t *cn, size_t cn_len,
                     bool printable, const uint8_t *names, size_t names_len, int64_t from, int64_t to, uint8_t *out,
                     size_t cap) {
    static const int AUTHORITY[] = {0, 5, 6}, SERVER[] = {0, 2}; // KeyUsage bits
    bool authority = issuer_len == 0;
    int64_t n = -1;
    uint8_t number[16];
    EVP_PKEY *subject = key_in(key, key_len), *signer = authority ? NULL : key_in(issuer_key, issuer_key_len);
    X509 *parent = authority ? NULL : cert_in(issuer, issuer_len), *cert = X509_new();
    X509_NAME *name = X509_NAME_new();
    BIO *pem = BIO_new(BIO_s_mem());
    BIGNUM *serial = NULL;
    EVP_PKEY *by = authority ? subject : signer;
    if (subject && by && cert && name && pem && (authority || parent) && RAND_bytes(number, sizeof number)) {
        number[0] &= 0x7f;
        serial = BN_bin2bn(number, sizeof number, NULL);
    }
    if (serial && X509_set_version(cert, X509_VERSION_3) && BN_to_ASN1_INTEGER(serial, X509_get_serialNumber(cert)) &&
        ASN1_TIME_set_posix(X509_getm_notBefore(cert), from) && ASN1_TIME_set_posix(X509_getm_notAfter(cert), to) &&
        X509_NAME_add_entry_by_NID(name, NID_commonName, printable ? V_ASN1_PRINTABLESTRING : V_ASN1_UTF8STRING, cn,
                                   (ossl_ssize_t)cn_len, -1, 0) &&
        X509_set_subject_name(cert, name) &&
        X509_set_issuer_name(cert, authority ? name : X509_get_subject_name(parent)) &&
        X509_set_pubkey(cert, subject) && (authority || add_names(cert, names, names_len)) &&
        add_usage(cert, authority ? AUTHORITY : SERVER, authority ? 3 : 2) && (authority || add_server_auth(cert)) &&
        add_key_id(cert) && add_constraints(cert, authority) &&
        X509_sign(cert, by, EVP_PKEY_id(by) == EVP_PKEY_ED25519 ? NULL : EVP_sha256()) && PEM_write_bio_X509(pem, cert))
        n = give(pem, out, cap);
    BN_free(serial);
    BIO_free(pem);
    X509_NAME_free(name);
    X509_free(cert);
    X509_free(parent);
    EVP_PKEY_free(signer);
    EVP_PKEY_free(subject);
    ERR_clear_error();
    return n;
}

// Connections

enum { MORE = 1, READY = 2, DATA = 3, CLOSED = 5, FAILED = -1, REFUSED = -2 };
enum { SHAKING, OPEN, ENDED, BROKEN };
enum { BY_CERT = 1, BY_ALERT = 2, BY_RULE = 3 };
enum { RULE_INTERNAL, RULE_RECORD, RULE_MAC, RULE_VERSION, RULE_SUITE, RULE_GROUP, RULE_NAME };

typedef struct {
    uint32_t kind, code;
} fault;

// One thread at a time: `tls.Conn` is linear, so Blood lends it to no other task.
typedef struct {
    SSL *ssl;
    SSL_CTX *paired; // A server's second certificate.
    int state;
    bool key_known, mismatch, leaf_matched;
    uint8_t leaf[32], key[32]; // The pin; `key` becomes the server's own once `leaf_matched`.
} cn_conn;

typedef struct {
    SSL_CTX *current, *paired;
} cn_server;

static SSL_CTX *context(void) {
    SSL_CTX *ctx = SSL_CTX_new(TLS_method());
    static const int GROUPS[] = {NID_X25519, NID_X9_62_prime256v1, NID_secp384r1};
    if (ctx && SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION) && SSL_CTX_set1_curves(ctx, GROUPS, 3) &&
        SSL_CTX_set_strict_cipher_list(ctx, "ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-ECDSA-AES128-GCM-SHA256:"
                                            "ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-AES256-GCM-SHA384:"
                                            "ECDHE-RSA-AES128-GCM-SHA256:ECDHE-RSA-CHACHA20-POLY1305")) {
        SSL_CTX_set_options(ctx, SSL_OP_NO_TICKET);
        SSL_CTX_set_session_cache_mode(ctx, SSL_SESS_CACHE_OFF);
        return ctx;
    }
    SSL_CTX_free(ctx);
    return NULL;
}

static cn_conn *conn_new(SSL_CTX *ctx) {
    cn_conn *c = OPENSSL_zalloc(sizeof *c);
    BIO *out = BIO_new(BIO_s_mem());
    SSL *ssl = SSL_new(ctx);
    if (!c || !out || !ssl) {
        SSL_free(ssl);
        BIO_free(out);
        OPENSSL_free(c);
        return NULL;
    }
    SSL_set0_wbio(ssl, out);
    SSL_set_app_data(ssl, c);
    c->ssl = ssl;
    return c;
}

void cn_tls_free(cn_conn *c) {
    if (!c) return;
    SSL_free(c->ssl);
    SSL_CTX_free(c->paired);
    OPENSSL_cleanse(c, sizeof *c);
    OPENSSL_free(c);
}

// The pinned leaf, or another of the same key, whatever its dates and names. TLS itself checks that
// the server holds that key.
static enum ssl_verify_result_t check_pin(SSL *ssl, uint8_t *alert) {
    cn_conn *c = SSL_get_app_data(ssl);
    uint8_t id[32], key[32];
    X509 *cert = SSL_get_peer_certificate(ssl);
    uint8_t *der = NULL;
    int len = cert ? i2d_X509(cert, &der) : 0;
    bool read = digest_of(der, len, id) && cert_key_id(cert, key);
    X509_free(cert);
    c->leaf_matched = read && CRYPTO_memcmp(id, c->leaf, 32) == 0;
    if (c->leaf_matched || (read && c->key_known && CRYPTO_memcmp(key, c->key, 32) == 0)) {
        memcpy(c->key, key, 32);
        return ssl_verify_ok;
    }
    c->mismatch = true;
    *alert = SSL_AD_BAD_CERTIFICATE;
    return ssl_verify_invalid;
}

// Certificates one after the other in DER.
static bool trust(SSL_CTX *ctx, const uint8_t *der, size_t len) {
    X509_STORE *store = X509_STORE_new();
    const uint8_t *at = der, *end = der + len;
    bool ok = store && len <= INT32_MAX; // `long` has 32 bits on Windows.
    while (ok && at < end) {
        X509 *cert = d2i_X509(NULL, &at, (long)(end - at));
        ok = cert && X509_STORE_add_cert(store, cert);
        X509_free(cert);
    }
    if (ok) SSL_CTX_set_cert_store(ctx, store);
    else X509_STORE_free(store);
    return ok;
}

// `host`: a DNS name when `dns`, otherwise the 4 or 16 bytes of an address. `pin`: empty, a leaf's
// SHA-256, or that and its key's; a pin replaces `roots`. Without `check`, and without a pin, any
// certificate is taken. AWS-LC checks no name when it is empty, and takes one that starts with a dot
// for all its subdomains: neither is a server's name.
uint64_t cn_tls_connect(const uint8_t *host, size_t host_len, bool dns, const uint8_t *roots, size_t roots_len,
                        const uint8_t *alpn, size_t alpn_len, const uint8_t *pin, size_t pin_len, bool check,
                        int64_t now) {
    if (host_len == 0 || (dns && host[0] == '.') || (pin_len != 0 && pin_len != 32 && pin_len != 64)) return 0;
    SSL_CTX *ctx = context();
    char *name = dns ? text_of(host, host_len) : NULL;
    bool ok = ctx && (name || !dns) && (pin_len || !check || trust(ctx, roots, roots_len));
    cn_conn *c = ok ? conn_new(ctx) : NULL;
    SSL_CTX_free(ctx);
    ok = c && (!dns || SSL_set_tlsext_host_name(c->ssl, name)) &&
         (alpn_len == 0 || SSL_set_alpn_protos(c->ssl, alpn, alpn_len) == 0);
    if (ok && pin_len) {
        c->key_known = pin_len == 64;
        memcpy(c->leaf, pin, 32);
        if (c->key_known) memcpy(c->key, pin + 32, 32);
        SSL_set_custom_verify(c->ssl, SSL_VERIFY_PEER, check_pin);
    } else if (ok && check) {
        X509_VERIFY_PARAM *param = SSL_get0_param(c->ssl);
        X509_VERIFY_PARAM_set_time_posix(param, now);
        X509_VERIFY_PARAM_set_hostflags(param,
                                        X509_CHECK_FLAG_NEVER_CHECK_SUBJECT | X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS);
        ok = dns ? X509_VERIFY_PARAM_set1_host(param, name, host_len) == 1
                 : X509_VERIFY_PARAM_set1_ip(param, host, host_len) == 1;
        SSL_set_verify(c->ssl, SSL_VERIFY_PEER, NULL);
    }
    OPENSSL_free(name);
    if (ok) SSL_set_connect_state(c->ssl);
    else cn_tls_free(c), c = NULL;
    ERR_clear_error();
    return (uint64_t)(uintptr_t)c;
}

static SSL_CTX *identity(const uint8_t *key, size_t key_len, const uint8_t *chain, size_t chain_len) {
    SSL_CTX *ctx = context();
    EVP_PKEY *private = key_in(key, key_len);
    BIO *in = bio_of(chain, chain_len);
    X509 *cert = next_cert(in);
    bool ok = ctx && private && cert && SSL_CTX_use_certificate(ctx, cert) && SSL_CTX_use_PrivateKey(ctx, private) &&
              SSL_CTX_check_private_key(ctx);
    X509_free(cert);
    while (ok && (cert = next_cert(in))) {
        ok = SSL_CTX_add1_chain_cert(ctx, cert);
        X509_free(cert);
    }
    // Reading stops at the end of the text, and not at a damaged certificate.
    ok = ok && ERR_GET_REASON(ERR_peek_last_error()) == PEM_R_NO_START_LINE;
    ERR_clear_error();
    BIO_free(in);
    EVP_PKEY_free(private);
    if (ok) return ctx;
    SSL_CTX_free(ctx);
    return NULL;
}

// Paired applications offer no ALPN protocol; browsers always offer one.
static enum ssl_select_cert_result_t choose(const SSL_CLIENT_HELLO *hello) {
    cn_conn *c = SSL_get_app_data(hello->ssl);
    const uint8_t *data;
    size_t len;
    if (c->paired &&
        !SSL_early_callback_ctx_extension_get(hello, TLSEXT_TYPE_application_layer_protocol_negotiation, &data, &len) &&
        !SSL_set_SSL_CTX(hello->ssl, c->paired))
        return ssl_select_cert_error;
    return ssl_select_cert_success;
}

void cn_tls_server_free(cn_server *s) {
    if (!s) return;
    SSL_CTX_free(s->current);
    SSL_CTX_free(s->paired);
    OPENSSL_free(s);
}

// `paired` may be empty. Zero when the key and the certificates do not go together.
uint64_t cn_tls_server_new(const uint8_t *key, size_t key_len, const uint8_t *chain, size_t chain_len,
                           const uint8_t *paired, size_t paired_len) {
    cn_server *s = OPENSSL_zalloc(sizeof *s);
    if (!s) return 0;
    s->current = identity(key, key_len, chain, chain_len);
    if (paired_len) s->paired = identity(key, key_len, paired, paired_len);
    if (!s->current || (paired_len && !s->paired)) {
        cn_tls_server_free(s);
        return 0;
    }
    SSL_CTX_set_select_certificate_cb(s->current, choose);
    return (uint64_t)(uintptr_t)s;
}

uint64_t cn_tls_accept(cn_server *s) {
    cn_conn *c = conn_new(s->current);
    if (c) {
        if (s->paired) {
            SSL_CTX_up_ref(s->paired);
            c->paired = s->paired;
        }
        SSL_set_accept_state(c->ssl);
    }
    ERR_clear_error();
    return (uint64_t)(uintptr_t)c;
}

static bool enter(cn_conn *c, int state) {
    ERR_clear_error();
    return c->state == state;
}

static int32_t leave(cn_conn *c, int32_t result, fault *why) {
    if (result == FAILED) {
        uint32_t error = ERR_peek_last_error();
        int reason = ERR_GET_REASON(error);
        c->state = BROKEN;
        why->kind = BY_RULE;
        why->code = RULE_INTERNAL;
        if (c->mismatch) {
            why->kind = BY_CERT;
            why->code = X509_V_ERR_APPLICATION_VERIFICATION;
        } else if (ERR_GET_LIB(error) == ERR_LIB_SSL && reason == SSL_R_CERTIFICATE_VERIFY_FAILED) {
            why->kind = BY_CERT;
            why->code = (uint32_t)SSL_get_verify_result(c->ssl);
        } else if (ERR_GET_LIB(error) == ERR_LIB_SSL && reason >= SSL_AD_REASON_OFFSET) {
            why->kind = BY_ALERT;
            why->code = (uint32_t)(reason - SSL_AD_REASON_OFFSET);
        } else if (ERR_GET_LIB(error) == ERR_LIB_SSL) {
            switch (reason) {
            case SSL_R_WRONG_VERSION_NUMBER:
            case SSL_R_HTTP_REQUEST:
            case SSL_R_HTTPS_PROXY_REQUEST: why->code = RULE_RECORD; break;
            case SSL_R_DECRYPTION_FAILED_OR_BAD_RECORD_MAC: why->code = RULE_MAC; break;
            case SSL_R_UNSUPPORTED_PROTOCOL: why->code = RULE_VERSION; break;
            case SSL_R_NO_SHARED_CIPHER: why->code = RULE_SUITE; break;
            case SSL_R_NO_SHARED_GROUP: why->code = RULE_GROUP; break;
            }
        }
    }
    ERR_clear_error();
    return result;
}

// How much of `rx` is whole records: `tls.io` finds the next record at the start of what is left. A
// header no record can have is given as it is, for the connection to refuse.
static size_t records(const uint8_t *rx, size_t len) {
    size_t at = 0;
    while (len - at >= 5) {
        size_t size = (size_t)rx[at + 3] << 8 | rx[at + 4];
        if (rx[at] < 20 || rx[at] > 23 || rx[at + 1] != 3 || size > SSL3_RT_MAX_ENCRYPTED_LENGTH) return len;
        if (len - at - 5 < size) break;
        at += 5 + size;
    }
    return at;
}

// Lends `rx` to the connection for one call.
static bool lend(cn_conn *c, const uint8_t *rx, size_t len) {
    BIO *in = bio_of(rx, len);
    if (!in) return false;
    BIO_set_mem_eof_return(in, -1);
    SSL_set0_rbio(c->ssl, in);
    return true;
}

static void reclaim(cn_conn *c, size_t len, uint64_t *used, uint64_t *pending) {
    *used = len - BIO_pending(SSL_get_rbio(c->ssl));
    SSL_set0_rbio(c->ssl, NULL);
    *pending = BIO_pending(SSL_get_wbio(c->ssl));
}

int32_t cn_tls_step(cn_conn *c, const uint8_t *rx, size_t len, uint64_t *used, uint64_t *pending, fault *why) {
    if (!enter(c, SHAKING)) return REFUSED;
    len = records(rx, len);
    if (!lend(c, rx, len)) return leave(c, FAILED, why);
    int rc = SSL_do_handshake(c->ssl);
    int32_t result = rc == 1 ? READY : SSL_get_error(c->ssl, rc) == SSL_ERROR_WANT_READ ? MORE : FAILED;
    reclaim(c, len, used, pending);
    if (result == READY) c->state = OPEN;
    return leave(c, result, why);
}

// One record of up to 16384 bytes.
int32_t cn_tls_open(cn_conn *c, const uint8_t *rx, size_t len, uint8_t *out, size_t cap, uint64_t *got,
                    uint64_t *used, uint64_t *pending, fault *why) {
    if (c->state == ENDED) return CLOSED;
    if (!enter(c, OPEN)) return REFUSED;
    len = records(rx, len);
    if (!lend(c, rx, len)) return leave(c, FAILED, why);
    int rc = SSL_read(c->ssl, out, cap > INT32_MAX ? INT32_MAX : (int)cap);
    int error = rc > 0 ? SSL_ERROR_NONE : SSL_get_error(c->ssl, rc);
    int32_t result = FAILED;
    if (rc > 0) {
        *got = (uint64_t)rc;
        result = DATA;
    } else if (error == SSL_ERROR_WANT_READ) result = MORE;
    else if (error == SSL_ERROR_ZERO_RETURN) {
        c->state = ENDED;
        result = CLOSED;
    }
    reclaim(c, len, used, pending);
    return leave(c, result, why);
}

static bool put(SSL *ssl, const uint8_t *data, size_t len) {
    while (len) {
        int n = SSL_write(ssl, data, len > 1 << 20 ? 1 << 20 : (int)len);
        if (n <= 0) return false;
        data += n;
        len -= (size_t)n;
    }
    return true;
}

// Writing stays possible once the peer has closed its side.
int32_t cn_tls_seal(cn_conn *c, const uint8_t *head, size_t head_len, const uint8_t *body, size_t body_len,
                    uint64_t *pending, fault *why) {
    if (!enter(c, OPEN) && !enter(c, ENDED)) return REFUSED;
    uint8_t whole[SSL3_RT_MAX_PLAIN_LENGTH];
    bool ok;
    if (head_len && body_len && head_len <= sizeof whole && body_len <= sizeof whole - head_len) {
        memcpy(whole, head, head_len);
        memcpy(whole + head_len, body, body_len);
        ok = put(c->ssl, whole, head_len + body_len);
    } else ok = put(c->ssl, head, head_len) && put(c->ssl, body, body_len);
    *pending = BIO_pending(SSL_get_wbio(c->ssl));
    return leave(c, ok ? DATA : FAILED, why);
}

// The new key's record leaves with the next bytes sealed. TLS 1.2 has none.
int32_t cn_tls_update(cn_conn *c, bool both, fault *why) {
    if (!enter(c, OPEN)) return REFUSED;
    bool ok = SSL_version(c->ssl) != TLS1_3_VERSION ||
              SSL_key_update(c->ssl, both ? SSL_KEY_UPDATE_REQUESTED : SSL_KEY_UPDATE_NOT_REQUESTED);
    return leave(c, ok ? DATA : FAILED, why);
}

uint64_t cn_tls_take(cn_conn *c, uint8_t *out, size_t cap) {
    if (cap > INT32_MAX) cap = INT32_MAX;
    int n = cap ? BIO_read(SSL_get_wbio(c->ssl), out, (int)cap) : 0;
    return n > 0 ? (uint64_t)n : 0;
}

// Bytes to send for `close_notify`; zero when the connection cannot say it.
uint64_t cn_tls_shutdown(cn_conn *c) {
    if (c->state != OPEN && c->state != ENDED) return 0;
    SSL_shutdown(c->ssl);
    ERR_clear_error();
    return BIO_pending(SSL_get_wbio(c->ssl));
}

bool cn_tls_is_open(cn_conn *c) { return c->state == OPEN || c->state == ENDED; }
bool cn_tls_is_ended(cn_conn *c) { return c->state == ENDED; }

// Whether the peer showed the pinned leaf itself, whose key is then written to `out`.
bool cn_tls_learned(cn_conn *c, uint8_t *out, size_t cap) {
    if (!c->leaf_matched || c->state == SHAKING || cap != 32) return false;
    memcpy(out, c->key, 32);
    return true;
}

// The name of a TLS 1.2 suite is that of the TLS 1.3 one with the same cipher.
uint64_t cn_tls_info(cn_conn *c, uint32_t *suite, uint32_t *group, uint32_t *scheme, uint32_t *chain,
                     int64_t *not_after, uint8_t *alpn, size_t cap) {
    const SSL_CIPHER *cipher = SSL_get_current_cipher(c->ssl);
    int kind = cipher ? SSL_CIPHER_get_cipher_nid(cipher) : 0;
    *suite = kind == NID_aes_128_gcm ? 0x1301 : kind == NID_aes_256_gcm ? 0x1302 : 0x1303;
    *group = SSL_get_curve_id(c->ssl);
    *scheme = SSL_get_peer_signature_algorithm(c->ssl);
    const STACK_OF(X509) *certs = SSL_get_peer_cert_chain(c->ssl);
    *chain = certs ? (uint32_t)sk_X509_num(certs) : 0;
    X509 *cert = SSL_get_peer_certificate(c->ssl);
    if (cert) ASN1_TIME_to_posix(X509_get0_notAfter(cert), not_after);
    X509_free(cert);
    const uint8_t *chosen = NULL;
    unsigned len = 0;
    SSL_get0_alpn_selected(c->ssl, &chosen, &len);
    if (len > cap) len = 0;
    if (len) memcpy(alpn, chosen, len);
    ERR_clear_error();
    return len;
}
