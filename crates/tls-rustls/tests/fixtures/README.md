# Test-only TLS fixtures

Generated with openssl for the loopback interop tests in
`../interop.rs`: a throwaway RSA CA (`ca.pem`) signing an RSA leaf
(`rsa-leaf.pem`/`rsa-key.pem`) and an ECDSA P-256 leaf
(`ecdsa-leaf.pem`/`ecdsa-key.pem`), both with SANs
`DNS:localhost, IP:127.0.0.1` and ~20-year validity so the tests
do not rot.

The private keys here are **test keys with no value** — they exist
so the hermetic tests need no openssl binary at test time. Never
trust this CA or reuse these keys for anything real. Regenerate
with openssl (`genrsa`/`ecparam` + `req -x509` CA + `x509 -req`
leaves with `basicConstraints=CA:false`, `extendedKeyUsage=
serverAuth`, the SANs above; convert keys to PKCS#8 with
`pkcs8 -topk8 -nocrypt`) rather than extending their use.
