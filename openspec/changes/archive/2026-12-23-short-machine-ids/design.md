# Design

An ID is 6 random bytes in hexadecimal, the length Docker prints. The API returns the same string, so a short ID needs no separate display form. IDs are not credentials: access is checked against the caller.

With 48 bits a repeat is unlikely but possible, and would replace a registered machine. Admission runs under the registry lock and returns `ABORTED` for a repeat.

Accepting an even shorter prefix, as Docker does, is not included.
