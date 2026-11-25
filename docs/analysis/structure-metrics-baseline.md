## Крейты

| крейт | файлов | строк | production | тесты | тесты % | fn | pub | unwrap |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `crates/neko-runtime` | 69 | 48940 | 31735 | 17205 | 35.2% | 1669 | 628 | 754 |
| `crates/neko-tui` | 20 | 38075 | 22037 | 16038 | 42.1% | 1106 | 280 | 255 |
| `crates/neko-control` | 25 | 34409 | 27848 | 6561 | 19.1% | 1085 | 390 | 468 |
| `crates/neko-import` | 21 | 20683 | 13957 | 6726 | 32.5% | 733 | 202 | 284 |
| `crates/neko-domain` | 24 | 15829 | 10607 | 5222 | 33.0% | 557 | 483 | 137 |
| `crates/neko-store` | 11 | 12726 | 7580 | 5146 | 40.4% | 352 | 166 | 566 |
| `crates/neko-platform` | 21 | 12113 | 9215 | 2898 | 23.9% | 513 | 253 | 212 |
| `crates/neko-api` | 5 | 4136 | 3680 | 456 | 11.0% | 226 | 192 | 25 |
| `bins/nekotui` | 4 | 3590 | 3194 | 396 | 11.0% | 95 | 11 | 18 |
| `tools/xtask` | 2 | 2590 | 2039 | 551 | 21.3% | 80 | 14 | 42 |
| `bins/nekotui-win-helper` | 2 | 833 | 683 | 150 | 18.0% | 30 | 1 | 9 |
| `bins/nekotui-helper` | 1 | 761 | 590 | 171 | 22.5% | 41 | 0 | 16 |
| `bins/nekotuid` | 3 | 626 | 523 | 103 | 16.5% | 17 | 3 | 16 |
| `tools/helper-probe` | 1 | 284 | 284 | 0 | 0.0% | 4 | 0 | 1 |
| `benches` | 3 | 6 | 6 | 0 | 0.0% | 0 | 0 | 0 |
| **итого** | 212 | **195601** | **133978** | **61623** | **31.5%** | 6508 | 2623 | 2803 |

## 25 крупнейших файлов по production-строкам

| production | тесты | тесты % | всего | fn | pub | файл |
|---:|---:|---:|---:|---:|---:|---|
| 9878 | 1402 | 12% | 11280 | 316 | 128 | `./crates/neko-control/src/app.rs` |
| 8453 | 3955 | 32% | 12408 | 291 | 4 | `./crates/neko-tui/src/app.rs` |
| 5091 | 2548 | 33% | 7639 | 229 | 101 | `./crates/neko-store/src/actor.rs` |
| 3762 | 1344 | 26% | 5106 | 158 | 97 | `./crates/neko-control/src/zapret.rs` |
| 3641 | 3212 | 47% | 6853 | 255 | 142 | `./crates/neko-tui/src/state.rs` |
| 2919 | 588 | 17% | 3507 | 83 | 18 | `./crates/neko-runtime/src/coordinator.rs` |
| 2582 | 1438 | 36% | 4020 | 143 | 31 | `./crates/neko-import/src/zapret/batconv.rs` |
| 2518 | 375 | 13% | 2893 | 81 | 35 | `./crates/neko-control/src/warp.rs` |
| 2475 | 1854 | 43% | 4329 | 153 | 29 | `./crates/neko-runtime/src/zapret/compiler.rs` |
| 2471 | 3088 | 56% | 5559 | 133 | 7 | `./crates/neko-tui/src/modal/mod.rs` |
| 2315 | 919 | 28% | 3234 | 99 | 42 | `./crates/neko-runtime/src/zapret/carrier.rs` |
| 2223 | 0 | 0% | 2223 | 49 | 22 | `./crates/neko-platform/src/elevation.rs` |
| 2106 | 915 | 30% | 3021 | 74 | 18 | `./crates/neko-control/src/layer.rs` |
| 1929 | 716 | 27% | 2645 | 88 | 87 | `./crates/neko-domain/src/zapret.rs` |
| 1871 | 138 | 7% | 2009 | 113 | 105 | `./crates/neko-api/src/client.rs` |
| 1871 | 1212 | 39% | 3083 | 161 | 32 | `./crates/neko-control/src/dns.rs` |
| 1841 | 2144 | 54% | 3985 | 101 | 7 | `./crates/neko-runtime/src/singbox/compiler.rs` |
| 1787 | 191 | 10% | 1978 | 48 | 5 | `./bins/nekotui/src/zapret.rs` |
| 1773 | 1655 | 48% | 3428 | 100 | 48 | `./crates/neko-runtime/src/zapret/tester.rs` |
| 1755 | 1821 | 51% | 3576 | 98 | 1 | `./crates/neko-tui/src/render.rs` |
| 1723 | 1082 | 39% | 2805 | 116 | 11 | `./crates/neko-import/src/protocols/uri.rs` |
| 1649 | 603 | 27% | 2252 | 60 | 9 | `./crates/neko-import/src/structured.rs` |
| 1462 | 539 | 27% | 2001 | 63 | 6 | `./crates/neko-import/src/normalize.rs` |
| 1438 | 551 | 28% | 1989 | 59 | 0 | `./tools/xtask/src/main.rs` |
| 1420 | 34 | 2% | 1454 | 36 | 5 | `./crates/neko-runtime/src/tester.rs` |

## Тестовые модули > 600 строк

| тестовых строк | всего | тесты % | модулей | файл |
|---:|---:|---:|---:|---|
| 3955 | 12408 | 32% | 24 | `./crates/neko-tui/src/app.rs` |
| 3212 | 6853 | 47% | 16 | `./crates/neko-tui/src/state.rs` |
| 3088 | 5559 | 56% | 12 | `./crates/neko-tui/src/modal/mod.rs` |
| 2548 | 7639 | 33% | 1 | `./crates/neko-store/src/actor.rs` |
| 2144 | 3985 | 54% | 1 | `./crates/neko-runtime/src/singbox/compiler.rs` |
| 2084 | 3108 | 67% | 1 | `./crates/neko-store/src/migrations.rs` |
| 1854 | 4329 | 43% | 1 | `./crates/neko-runtime/src/zapret/compiler.rs` |
| 1821 | 3576 | 51% | 5 | `./crates/neko-tui/src/render.rs` |
| 1655 | 3428 | 48% | 1 | `./crates/neko-runtime/src/zapret/tester.rs` |
| 1438 | 4020 | 36% | 1 | `./crates/neko-import/src/zapret/batconv.rs` |
| 1402 | 11280 | 12% | 3 | `./crates/neko-control/src/app.rs` |
| 1344 | 5106 | 26% | 1 | `./crates/neko-control/src/zapret.rs` |
| 1212 | 3083 | 39% | 1 | `./crates/neko-control/src/dns.rs` |
| 1082 | 2805 | 39% | 1 | `./crates/neko-import/src/protocols/uri.rs` |
| 1032 | 2207 | 47% | 1 | `./crates/neko-domain/src/layer.rs` |
| 970 | 1879 | 52% | 4 | `./crates/neko-tui/src/table.rs` |
| 919 | 3234 | 28% | 2 | `./crates/neko-runtime/src/zapret/carrier.rs` |
| 915 | 3021 | 30% | 2 | `./crates/neko-control/src/layer.rs` |
| 834 | 1519 | 55% | 1 | `./crates/neko-tui/src/chain_view.rs` |
| 761 | 2154 | 35% | 3 | `./crates/neko-domain/src/server.rs` |
| 719 | 1408 | 51% | 1 | `./crates/neko-domain/src/runtime.rs` |
| 716 | 2645 | 27% | 1 | `./crates/neko-domain/src/zapret.rs` |
| 654 | 1447 | 45% | 1 | `./crates/neko-runtime/src/sidecar/process.rs` |
| 653 | 1641 | 40% | 2 | `./crates/neko-runtime/src/warp/register.rs` |
| 647 | 1227 | 53% | 1 | `./crates/neko-import/src/lib.rs` |
| 619 | 1100 | 56% | 1 | `./crates/neko-runtime/src/zapret/capabilities.rs` |
| 603 | 2252 | 27% | 2 | `./crates/neko-import/src/structured.rs` |
| 602 | 1326 | 45% | 1 | `./crates/neko-runtime/src/dns/spec.rs` |

Файлов с production ≥ 1000 строк: **32**, в них **78952** production-строк (59% от всех production-строк).
