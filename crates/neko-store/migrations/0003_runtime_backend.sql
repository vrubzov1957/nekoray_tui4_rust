ALTER TABLE servers ADD COLUMN runtime_backend TEXT NOT NULL DEFAULT 'sing_box'
    CHECK(runtime_backend IN ('sing_box','xray'));
