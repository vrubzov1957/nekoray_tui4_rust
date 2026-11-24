-- `ADR-0247`: the profile router is a router.
--
-- `profiles.ports` is a JSON array of local SOCKS ports the router serves; the empty array is the
-- new base state ("off everywhere"). `final_port` and `split_rules.target_port` name a local SOCKS
-- channel for the fallback and for one rule, which is what makes "send this domain to :2081"
-- expressible. All three are additive: a database written before this step reads as a router with
-- no ports, which is exactly the off state.
ALTER TABLE profiles ADD COLUMN ports TEXT NOT NULL DEFAULT '[]';
ALTER TABLE profiles ADD COLUMN final_port INTEGER;
ALTER TABLE split_rules ADD COLUMN target_port INTEGER;
