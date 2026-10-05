-- The engine family of a zapret strategy (handbook `nekors-zapret2-implementation-foundation-handbook-v1`
-- §8.1, decision X2).
--
-- The engine is a property of the *strategy*, not of the machine, so a strategy list can hold
-- `nfqws` and `nfqws2` strategies side by side and the row has to be able to say which is which
-- without parsing `ir_json`. The column is that projection — the same principle as
-- `servers.runtime_backend` (ADR-0015 decision 3): the compact list query reads a column, never the
-- full IR.
--
-- The migration is purely additive: `ALTER TABLE … ADD COLUMN` with a constant `NOT NULL DEFAULT`
-- and a `CHECK` that every existing row already satisfies (`nfqws1`). SQLite accepts a `CHECK` on
-- an added column, the table is not rebuilt and foreign-key enforcement does not have to be toggled,
-- so unlike `0004`/`0005`/`0008` there is no cascade to avoid. A database that reaches v11 by any
-- route ends up in the same shape.
ALTER TABLE zapret_strategies
    ADD COLUMN engine_family TEXT NOT NULL DEFAULT 'nfqws1'
    CHECK(engine_family IN ('nfqws1','nfqws2'));

-- The engine filter and the `(group, engine, order)` list scan both read this index, so the list
-- path never materialises `ir_json` (handbook §8.1 rule 2).
CREATE INDEX IF NOT EXISTS idx_zapret_strategies_group_engine
    ON zapret_strategies(group_id, engine_family, sort_order, id);
