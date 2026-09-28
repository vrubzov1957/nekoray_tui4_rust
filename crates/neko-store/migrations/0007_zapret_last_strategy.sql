-- The raw tier's *remembered choice*, as distinct from what is running.
--
-- `zapret_strategies.active` and `zapret_engine_state.active_strategy_id` answer "what is steering
-- right now", and a `Disable` clears both because after it nothing is. That is correct and stays —
-- ADR-0037 is the record of what happens when a surface treats those as a memory of intent.
--
-- What they cannot answer is "which strategy did the user pick". The `z` control has no selection of
-- its own while the virtual group is closed, so it falls back to the persisted active strategy and
-- then to the first in the catalog; clearing `active` on every stop therefore meant that turning the
-- raw tier off and on again silently moved the user from the strategy they had chosen back to the
-- first one. Reported as: "по умолчанию первую включаем, но если пользователь ранее когда-либо
-- включал другую — то при следующей активации zapret режима активироваться должна эта, а не первая".
--
-- So the choice gets its own column and its own lifetime: written by `enable`, the only place a
-- strategy is chosen, and deliberately *not* cleared by `disable`/`teardown`, because surviving a
-- stop is the whole point of it. It lives on the single engine-state row rather than in a table of
-- its own because it is one machine-wide preference about the one machine-wide engine slot.
--
-- `ON DELETE SET NULL`: removing a strategy from the catalog must not leave the remembered id
-- pointing at a row that no longer exists. The TUI's fallback chain treats a `NULL` here exactly as
-- it treats "never chose" — it moves on to the first strategy — so the delete path needs no repair
-- step of its own.

ALTER TABLE zapret_engine_state ADD COLUMN last_strategy_id TEXT
    REFERENCES zapret_strategies(id) ON DELETE SET NULL;
