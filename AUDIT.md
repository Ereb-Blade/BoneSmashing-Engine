# Технический аудит BoneSmashing Engine

Обновлено: 1 декабря 2026 года.

## Состояние проверок

Последняя локальная проверка исходников:

- `cargo fmt --all -- --check`
- `cargo test --all-targets --all-features`: 148 library и 192 binary теста прошли;
- `cargo test --lib renderer::gltf::tests`: 23 glTF-теста прошли;
- `cargo test --lib renderer::material::tests`: 6 mipmap/material-тестов прошли;
- `cargo clippy --all-targets --all-features -- -D warnings`
- `git diff --check`
- PowerShell parser для `scripts/renderer-smoke.ps1` и разбор JSON smoke-сцены.

Workflow `.github/workflows/ci.yml` дополнительно проверяет `cargo check`,
тесты и Clippy с `--all-features`. Его отдельный Windows PowerShell шаг
проверяет синтаксис smoke-сценария и JSON демо-сцены. GPU benchmark не
запускается на hosted CI runner: для него нужны дисплей и совместимый адаптер.

На локальном NVIDIA GeForce GTX 650 каждый из девяти вариантов Quick smoke
проверен профилем. В одном полном запуске драйвер завершил процесс с ошибкой
WGL при старте варианта PCF; отдельные повторные запуски PCF 2 и 16 прошли.
Сценарий сохраняет логи и сверяет итоговые настройки с JSON-профилем, а не
считает один код завершения подтверждением качества рендера.
После последних изменений GUI не запускался повторно из-за ранее сообщённых
сбоев GPU. GLTF loader дополнительно проверен на локальных анимационных моделях
и на 301 morph target;
scene validation принимает такие массивы и продолжает отклонять нечисловые веса.
На локальном импортёре тяжёлая модель была проверена вручную: после последней
оптимизации зависания уже не наблюдалось.

## Что сделано

### Границы Engine и асинхронный I/O

- `src/engine.rs` владеет `World`, камерой, runtime-анимацией и публичным
  API управления асинхронной загрузкой сцен и импортом assets.
- `src/io_jobs.rs` выполняет scene/asset jobs, сообщает состояние, результат
  и ошибку, а также поддерживает отмену и запрет перекрывающихся jobs.
- `src/app.rs` остаётся Winit host-слоем и связывает Engine, Renderer и Editor.
- Поведение Engine API покрыто тестами сцен, камеры, анимации и I/O jobs.

### Renderer

`Renderer` остаётся фасадом, а ответственность распределена по модулям:

- `src/renderer/types.rs` — настройки и snapshot-типы;
- `src/renderer/timing.rs` — GPU timestamp profiling;
- `src/renderer/environment.rs` — HDR загрузка и состояние окружения;
- `src/renderer/assets.rs` — asset upload, remap и восстановление ресурсов;
- `src/renderer/culling.rs` — frustum, shadow и visibility helpers;
- `src/renderer/batching.rs` — batching и сортировка;
- `src/renderer/resources.rs` — surface/frame/texture/bind-group factories;
- `src/renderer/state/frame.rs` — подготовка кадра;
- `src/renderer/state/passes.rs` — кодирование shadow, opaque, transparent,
  glass, postprocess и selected-object outline passes;
- `src/renderer/pipeline.rs` — GPU-пайплайны, включая силуэтный контур выбранных
  объектов и контур рёбер для плоских мешей;
- `src/renderer/state.rs` — жизненный цикл GPU Renderer и orchestration кадра.

Крупный glTF loader разделён по ответственностям:

- `src/renderer/gltf.rs` — public facade и orchestration загрузки;
- `src/renderer/gltf/geometry.rs` — geometry, UV, tangents, skin и morph targets;
- `src/renderer/gltf/hierarchy.rs` — node hierarchy, skins и world transforms;
- `src/renderer/gltf/animation.rs` — clips, sampling и crossfade;
- `src/renderer/gltf/materials.rs` — PBR-материалы и glTF extensions;
- `src/renderer/gltf/images.rs` — decode/resize, mipmap и memory budgets.

Импорт текстур ускорен через `rayon`: декодирование и первичная обработка
изображений выполняются параллельно, mipmap-подготовка распределена по
изображениям и пикселям. Бюджеты памяти и все существующие ограничения
сохранены. Для параллельной генерации mipmap добавлены проверки на эквивалентные
результаты и edge cases прозрачности.

Порядок проходов, публичные вызовы Renderer и поведение материалов, теней,
GLTF/OBJ импорта и scene format сохраняются. Profile JSON подтверждает
фактически применённые render scale, MSAA, shadows и PCF; также содержит
путь, имя и число mip levels загруженного HDR-окружения.

### Editor и сцены

- `src/editor/panels.rs`, `history.rs`, `selection.rs` и `profile.rs`
  отделяют панели, undo/redo, выбор и настройки profile capture от Editor facade.
- `src/editor/viewport.rs` содержит projection/picking, marquee selection,
  gizmo interaction, multi-drag и отрисовку viewport overlays.
- `src/editor/mod.rs` больше не содержит реализацию viewport picking/gizmo:
  он остаётся orchestration-слоем frame lifecycle и связыванием UI с World.
- Viewport поддерживает одиночный клик, рамочное выделение ЛКМ и добавление/
  снятие объектов через `Ctrl+ЛКМ`. Для всех выбранных объектов используется
  тонкий контур по силуэту (с отдельным отображением граничных рёбер плоских
  мешей), а pivot gizmo размещается в среднем мировом положении multi-selection.
  `Move`, `Rotate` и `Scale` применяются ко всем выбранным объектам одним
  batch-transform.
  Захват одного из выделенных объектов ЛКМ перемещает всю multi-selection в
  плоскости viewport и сохраняется как один undo/redo шаг.
- `src/scene/world.rs`, `build.rs`, `serialization.rs` и `io.rs` разделяют
  runtime World, восстановление World и scene format с миграциями.
- Scene format версии 10 поддерживает hierarchy, анимацию, локальные lights,
  renderer settings, материалы, morph weights и HDR environment. GLTF morph
  weights не ограничиваются 256 целями; при импорте и сохранении по-прежнему
  отклоняются нечисловые значения.
- Линейная интерполяция morph weights избегает промежуточного переполнения.
  Нечисловые результаты анимационной выборки не применяются к World; ошибка
  выводится в терминал, а проблемное воспроизведение останавливается.
- Smoke fixture `assets/scenes/renderer_smoke.bse-scene` использует только
  built-in meshes/materials и tracked HDR, поэтому не зависит от импортных
  моделей для проверки загрузки сцены.
- `assets/scenes/city_at_sunset.bse-scene` — демонстрационная сцена с 758
  объектами, тремя модельными группами, четырьмя lights и HDR. Связанные GLB и
  HDR сопровождаются атрибуцией и лицензиями в папках assets.

### Benchmark и автоматизация

- CLI benchmark поддерживает сцену, размер окна, render scale, shadows,
  shadow PCF, MSAA и повторные захваты.
- `scripts/renderer-smoke.ps1` предоставляет Quick и Matrix режимы. Каждый
  запуск получает отдельные логи и профиль; итоговые render settings
  сверяются с запросом, неподдерживаемый MSAA явно помечается skipped.
- Smoke результаты и summary CSV пишутся в `target/renderer-smoke/`.
- Документация запусков находится в `README.md`; GPU smoke отделён от CI,
  где нет гарантированного GPU/display.

## Оставшиеся крупные модули

Размеры исходников на дату аудита (примерные строки):

| Модуль | Строк | Следующая зона внимания |
| --- | ---: | --- |
| `src/editor/mod.rs` | 2932 | Editor frame lifecycle и UI orchestration |
| `src/scene/io.rs` | 2245 | Scene format, загрузка, сохранение, миграции и validation |
| `src/app.rs` | 1948 | Window host, benchmark и integration orchestration |
| `src/renderer/state.rs` | 1583 | Renderer lifecycle и GPU orchestration |
| `src/scene/world.rs` | 1651 | World, hierarchy, transforms и runtime state |
| `src/renderer/gltf.rs` | 1304 | Public facade и оркестрация загрузки |

Дополнительные glTF-модули распределены по ответственностям:

| Модуль | Строк |
| --- | ---: |
| `src/renderer/gltf/animation.rs` | 605 |
| `src/renderer/gltf/geometry.rs` | 419 |
| `src/renderer/gltf/hierarchy.rs` | 478 |
| `src/renderer/gltf/images.rs` | 447 |
| `src/renderer/gltf/materials.rs` | 694 |
| `src/editor/viewport.rs` | 986 |

Дальнейшие изменения этих модулей должны идти по измеряемой необходимости и
сохранять существующие API и поведение. Не дробить код только ради уменьшения
файлов: сначала выделять границы по ответственности, затем закреплять их
тестами и benchmark-профилями.

## Рекомендуемое продолжение

1. Добавить измерение времени каждого этапа импорта: чтение файла, decode,
   resize, mipmap и GPU upload. Это позволит подтвердить реальное ускорение
   и найти оставшиеся узкие места на конкретной тяжёлой модели.
2. Упростить orchestration в `scene/io.rs` и `app.rs`
   отдельными законченными срезами без смены пользовательского поведения.
3. Использовать smoke scene как быстрый функциональный baseline, а
   `city_at_sunset` и существующие stress scenes — для профилирования на
   реальном GPU. Оптимизировать только после сравнения одинаковых профилей.
4. Сохранять графический benchmark локальным/на выделенном GPU runner; оставить
   hosted CI для тестов, сборки, lint и статической проверки fixture/script.

## Инварианты перед merge

1. `cargo fmt --all -- --check`
2. `cargo check --all-targets --all-features`
3. `cargo test --all-targets --all-features`
4. `cargo clippy --all-targets --all-features -- -D warnings`
5. `git diff --check`
6. Для Renderer изменений — целевые GLTF, shadow, transparency, mipmap,
   scene fixture tests; при доступном GPU — renderer smoke workflow.
