db.rs must not be exposed outside `core`, this is the absolute rule.

core can pass `Thread`, `StoredMessage`, `RequestUsage` outside.
core must not accept `Thread`, `StoredMessage`, `RequestUsage` as function arguments from outside.
