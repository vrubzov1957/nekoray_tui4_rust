-- The degree of a strategy's last probe: how many of §9.4's endpoints answered, out of how many,
-- and which service groups came back whole.
--
-- Why this is stored rather than derived from `test_outcome`: the verdict is lossy in a way the user
-- notices. `neko_runtime::zapret::tester::overall_outcome` maps both "8 of 9 endpoints answered" and
-- "nothing answered and something was cut" to `unreachable`, so a row carrying only the verdict
-- cannot tell a strategy that nearly works from one that does not work at all — and ranking
-- strategies against each other is the entire purpose of the sweep that reads these columns back.
-- The counts are the ranking key; the group list is what makes a partial result readable
-- ("YouTube came back, Discord did not") without re-probing the network.
--
-- All three are written together by the one call that records an observation
-- (`zapret_record_test`), so a row cannot carry one without the others. `test_answered` and
-- `test_total` are both zero until a probe actually ran, which is how "never probed" stays
-- distinguishable from "probed and nothing answered".
--
-- `test_clear_groups` is a comma-separated list in `MVP_TARGETS` order. A list rather than a bitmask
-- because the group names are the tester's own vocabulary
-- (`neko-runtime::zapret::tester::MVP_TARGETS`) and a mask would be a second, silently-drifting copy
-- of it — the failure mode a mask invites is a reordered or renamed target group that keeps
-- decoding into a plausible-looking wrong answer.

ALTER TABLE zapret_strategies ADD COLUMN test_answered INTEGER NOT NULL DEFAULT 0;
ALTER TABLE zapret_strategies ADD COLUMN test_total INTEGER NOT NULL DEFAULT 0;
ALTER TABLE zapret_strategies ADD COLUMN test_clear_groups TEXT NOT NULL DEFAULT '';
