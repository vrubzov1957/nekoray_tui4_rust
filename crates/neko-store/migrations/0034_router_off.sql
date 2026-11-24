-- `ADR-0247`: `Off` is row 0 of the routers list, and it is a state of the active router rather
-- than the absence of one. The active row keeps the selection memory (which node the channels last
-- used) while `routing_off = 1` makes the compiler see a router with no port and no fallback target.
--
-- The default is **1**: "off is the base state" is the whole premise of the iteration, so a fresh
-- database and an upgraded one both start parked. Selecting a router is what turns routing on.
ALTER TABLE app_state ADD COLUMN routing_off INTEGER NOT NULL DEFAULT 1 CHECK(routing_off IN (0, 1));
