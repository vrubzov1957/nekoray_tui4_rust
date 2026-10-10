# Участие в разработке

База для контрибьюторов: как собрать проект из исходников, что прогнать перед отправкой и где лежит сопутствующая документация. Раздел будет расти вместе с проектом.

## 🤝 Сборка из исходников

Для локальной разработки требуются:
* **Rust 1.98+** (редакция 2024)
* Командный раннер [**`just`**](https://github.com/casey/just)
* Git, Docker / Colima

```bash
# Клонирование репозитория
git clone https://github.com/OWNER/THIS_REPO.git
cd THIS_REPO

# Загрузка зависимостей и бинарников upstream-ядер
just setup

# Запуск в изолированном dev-окружении (не трогает боевые конфиги)
just dev

# Сборка дистрибутива и прогон системного теста
just package
just run-package doctor
```

## ✅ Проверки перед отправкой

```bash
# Статические инварианты репозитория (ADR, пины, guard'ы, структура)
python3 scripts/verify-static.py

# Полная сборка и системный доктор дистрибутива
just package
just run-package doctor
```

`verify-static.py` должен отвечать `N passed, 0 failed`; известное предупреждение про отсутствующие собранные кэши (`dist`, `target`) не является ошибкой.

## 📚 Сопутствующая документация

* [`docs/architecture/`](docs/architecture/) — устройство подсистем;
* [`docs/adr/`](docs/adr/) — принятые решения (ADR) и их пересмотр;
* [`docs/release.md`](docs/release.md) — ручной workflow релизов и состав бандла;
* [`docs/upstream-pinning.md`](docs/upstream-pinning.md) — как поднимать пины `sing-box`/`xray` вместе с дайджестами.
