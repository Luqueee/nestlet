Throwaway test PKI for the controlled registry in `tests/registry_pull.rs`: a CA and a
`localhost`/`127.0.0.1` server certificate signed by it, valid for 100 years. The CA key was
deleted after signing. These files protect nothing; never trust the CA anywhere else.
