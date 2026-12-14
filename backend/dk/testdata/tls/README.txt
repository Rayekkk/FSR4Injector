Test-only TLS material for dk::net tests (a local HTTPS server on 127.0.0.1): a CA, a server certificate for
localhost/127.0.0.1 signed by it, and another CA that trusts nothing here. Not a secret: the key protects nothing,
the CA key was deleted, and nothing here is ever shipped.
