# BoneSmashing Engine — технический аудит и roadmap

Дата аудита: 1 декабря 2026 г.; обновление статуса P0-01: 4 декабря 2026 г.
Объём: исходники `src/`, manifest/lockfile, README, текущий аудит, CI, smoke-скрипт и сценовые fixtures.
Исходный аудит не изменял production-код. Последующее выполнение P0-01 изменило renderer; обновлённые факты и результаты проверок отмечены ниже. Факты отделены от оценки архитектурных рисков и рекомендаций.

## 1. Executive Summary

BoneSmashing Engine — уже рабочая Rust/wgpu-основа для исследования рендеринга, импорта моделей и редактирования сцен, но пока не универсальный движок. Это не «пустой рендерер»: подтверждены PBR/IBL, несколько типов освещения, directional/spot shadows, MSAA, forward GPU instancing, frustum culling, glTF-анимация, сериализация с миграциями, редакторские undo/redo и CPU/GPU profiling. Тестовые сцены включают сотни и более тысячи объектов.

Наиболее перспективно развивать его как **компактный Rust-native engine для desktop и средних по размеру сцен**, а не копировать целиком Unity или Unreal. P0-01 теперь реализован: morph targets вычисляются в shader по per-instance weights, не мутируя общий vertex buffer. Далее следует закрепить воспроизводимую телеметрию, управляемое владение asset/GPU-ресурсами и проектный формат, а затем оптимизировать горячий путь рендеринга по измерениям. Content Browser и полноценные Material Assets логично строить поверх этих основ.

Ранее подтверждённое ограничение — `Renderer::prepare_frame` изменял общий vertex buffer при CPU-деформации morph targets — устранено. Renderer теперь хранит базовые morph deltas в общем storage buffer и веса в компактном per-instance storage buffer; shader выбирает их через instance metadata. Это сохраняет GPU instancing и допускает совместное применение morph deformation и skeletal skinning. Данные morph targets остаются ограничены суммарными storage-buffer/buffer limits конкретного адаптера; на превышение возвращается явная ошибка.

В исходном аудите P0-01 был единственной найденной Critical correctness-задачей: поддерживаемая функция morph targets не обеспечивала независимую деформацию объектов с общим MeshId. Эта проблема исправлена в ходе последующей реализации. Производительность на GPU не измерялась; числа FPS и заявления о скорости не приводятся.

Реализация проверена командами `cargo fmt --all -- --check`, `cargo check --all-targets --all-features`, `cargo test --all-targets --all-features`, `cargo clippy --all-targets --all-features -- -D warnings` и `git diff --check`. Тесты: 157 library и 201 binary прошли. Renderer smoke benchmark на NVIDIA GeForce GTX 650 прошёл для baseline-сцены. CPU/unit и WGSL validation tests покрывают независимые веса экземпляров, индексный выбор delta, совместимость morph/skin metadata и batching. Smoke не содержит morph fixture, а GPU image/readback regression не реализован; визуальная корректность morph deformation на GPU не подтверждена.

## 2. Текущее состояние движка

Статусы означают:

- **Реализовано** — рабочий путь есть в исходниках и покрыт целевыми тестами или fixtures.
- **Частично** — основная функция существует, но есть существенные ограничения.
- **Нет** — отдельной системы/реализации в репозитории не обнаружено.
- **Не подтверждено** — исходники позволяют предположить, но результат требует запуска на целевом GPU/ОС.

| Подсистема | Статус по исходникам | Подтверждённое текущее состояние |
|---|---|---|
| Host / Engine API | Частично | Winit event loop находится в `src/app.rs`; публичный `Engine` в `src/engine.rs` владеет `World`, камерой, runtime-анимацией и I/O jobs. Renderer и Editor связываются host-слоем, а не автономным игровым runtime. |
| Scene / World | Реализовано, с ограниченной моделью данных | `World` хранит рендер-объекты и группы/узлы, stable monotonic IDs, hierarchy, локальные lights и кэши мировых матриц. Нет универсальной component registry/ECS. |
| Renderer | Реализовано как forward renderer | `wgpu`, HDR `Rgba16Float`, ACES tone mapping, PBR, image-based lighting, directional и spot shadow maps, alpha blending, отдельный стеклянный pass, MSAA и screen-space culling. Morph targets применяются в shader с per-instance weights без изменения общих vertex buffers. |
| GPU instancing / batching | Реализовано | Opaque и shadow draw группируются по `(MeshId, MaterialId)`; диапазоны экземпляров передаются одним indexed instanced draw. Alpha-blended объекты сортируются и идут отдельными instance ranges/draws. |
| Culling | Частично | CPU frustum culling по bounding sphere; skinned meshes намеренно не отсекаются. Off-screen shadow casters всё ещё подготавливаются для shadow pass. Нет occlusion culling, LOD и GPU-driven culling. |
| Материалы / текстуры | Частично | Есть `MaterialParams`, GPU bind groups, mip chains, PBR-текстуры и ряд glTF extensions. Редактор открывает ограниченный Material Inspector (roughness/metallic); независимых сериализуемых Material Assets и общей texture registry нет. |
| glTF / OBJ | Реализовано с ограничениями | CPU parsing, валидация, текстурные бюджеты, GPU upload; glTF hierarchy, skins, morph targets и animation sampling; OBJ/MTL — ограниченный набор свойств. Четыре крупнейших skin influences сохраняются на вершину, даже если источник содержит JOINTS/WEIGHTS_1. |
| Animation | Частично | glTF STEP/LINEAR/CUBICSPLINE, skeletal skinning, per-instance GPU morph deformation, cross-fade двух клипов и опциональный W/Shift keyboard controller. Морфы совместимы со skinning и GPU instancing; общий morph storage ограничен GPU adapter limits. Нет state machine, layers, root motion, retargeting и animation graph. |
| Scene format | Реализовано для текущего набора сущностей | JSON `bse-scene`, версия 10, миграции версий 1–9, проверка входа, группы, иерархия, lights, камера, renderer settings, environment, morph weights, animation playback и ограничения размера/количества. |
| Асинхронный I/O | Частично | Один активный scene/asset job; parsing выполняется в worker thread; GPU upload и восстановление сцены выполняются на host/render thread. Отмена сбрасывает receiver, но не останавливает worker. Нет прогресса по стадиям. |
| Asset management | Частично | `MeshId`/`MaterialId` — индексы в `Vec`; загрузка дописывает ресурсы, сцена remap-ит retained assets при restore. Нет project Asset Database, GUID, глобального GPU budget, hot reload или LRU. |
| Editor | Частично, уже применим к сценам | egui Scene/Lights/Animation/Render панели, иерархия, inspector, picking, multi-select, gizmos, import/open/save, undo/redo до 32 снимков. Нет Content Browser, dockable layout, prefab/material editor, timeline или multi-viewport. |
| Profiling / benchmark | Реализовано для ограниченного набора задач | CPU breakdown, опциональные GPU timestamps по pass-ам, JSON с samples/median/p95, CLI benchmark повторов, синтетические 1k/10k/100k кубы и PowerShell GPU smoke. Текущие цифры для конкретного адаптера этим аудитом не снимались. |
| Physics / audio / scripting / particles / terrain / navigation | Нет | Отдельных подсистем и зависимостей для них в проекте нет. |
| CI | Частично | GitHub Actions на `windows-latest` выполняет fmt/check/test/Clippy и проверяет JSON/smoke script. Не выполняет GPU rendering и не проверяет другие OS/backend. |

### Объём и крупные модули

В `src/` основные крупные файлы по текущей копии: `src/editor/mod.rs` (~2932 строки), `src/scene/io.rs` (~2366), `src/renderer/pipeline.rs` (~2287), `src/app.rs` (~2025), `src/scene/world.rs` (~1807), `src/renderer/state.rs` (~1690), `src/renderer/gltf.rs` (~1344), `src/renderer/material.rs` (~986), `src/editor/viewport.rs` (~986). Уже существуют более узкие модули `renderer/state/frame.rs`, `renderer/state/passes.rs`, `renderer/gltf/*`, `editor/panels/*`. Размер сам по себе не является дефектом; дальнейшее разделение нужно делать при появлении чётких границ ответственности и тестов.

## 3. Архитектурная карта

```text
main.rs
  └─ App (Winit host, event loop, benchmark)
      ├─ Engine
      │   ├─ World: RenderObject + ModelGroup hierarchy + LocalLight
      │   ├─ Camera / animation runtime
      │   └─ IoJobQueue: scene parse / asset parse
      ├─ Renderer (wgpu Device/Queue/Surface)
      │   ├─ Vec<Mesh> / Vec<Material>
      │   ├─ asset parse → upload/remap
      │   ├─ frame preparation → culling → batching → shadow/scene/postprocess passes
      │   └─ CPU timings + optional GPU timestamp profiler
      └─ DebugUi (egui panels, editor commands, undo snapshots)

SceneFile JSON
  └─ validate + resolve paths + parse referenced assets on worker
      └─ build World + upload GPU resources + restore editor state
```

Фактические модули: `src/app.rs` — host/orchestration и benchmark; `src/engine.rs` — публичный runtime facade; `src/scene/{world,entity,build,io,serialization,transform}.rs` — сцена, hierarchy, JSON и восстановление; `src/renderer/` — GPU runtime, pipeline, ресурсы, assets, materials и importers; `src/editor/` — интерфейс, panels, selection, viewport и history.

### Сильные стороны

- Код уже имеет реальные модульные границы между host, Engine facade, World, Renderer и Editor; переписывание целиком не обосновано.
- Renderer поддерживает настоящие forward PBR BRDF и HDR IBL (diffuse irradiance, GGX-prefiltered environment, BRDF LUT), а не только unlit/demo shading.
- Draw batching и GPU instancing уже реализованы; добавлять их «с нуля» не нужно.
- Импортёр проверяет vertex data и ограничивает размер текстур/изображений и mipmap memory; mip generation учитывает sRGB, normal maps и alpha edges.
- Scene format проверяет данные и имеет миграции; scene load восстанавливает World только после успешной загрузки и имеет тесты fixtures.
- Editor command/edit пути и Undo/Redo покрыты тестами; есть multi-select и batch transforms.
- Существует измерительный контур: CPU timings, адаптерные GPU timestamps, JSON profile с median/p95, repeatable CLI и smoke script.
- Rust + wgpu дают подходящую базу для управляемого по памяти desktop engine и нескольких графических backend-ов, если capability/CI матрица будет расширена.

### Слабые стороны и технический долг

1. **Morph targets были не per-instance.** Исправлено в P0-01: runtime shader применяет per-instance веса к общим morph deltas без CPU пересчёта/загрузки полного vertex buffer. Остаточное ограничение — aggregate storage-buffer capacity адаптера; GPU визуальная regression-проверка пока отсутствует.
2. **Индексные ресурсы без отдельной базы ассетов.** `MeshId`/`MaterialId` — `usize`-индексы в GPU `Vec`; remapping при смене сцены требует согласованного обновления ссылок в World.
3. **Дорогая CPU-подготовка повторяется.** Каждый кадр строятся массивы model matrices, traversed objects, HashMap batches, packed instance vectors и GPU writes; большинство объектов проверяется CPU независимо. Кэш World не устраняет полный обход/сборку.
4. **Нет глобального memory/residency policy.** Есть лимиты отдельных импортов и проверки некоторых GPU limits, но не общего бюджета одновременно загруженных Mesh/Material/texture resources.
5. **Малоуровневые жизненные циклы сведены в большие orchestration-модули.** Наиболее заметны `app.rs`, `editor/mod.rs`, `scene/io.rs`, `renderer/state.rs` и большой WGSL-containing `renderer/pipeline.rs`. Изменения в них требуют осторожных локальных срезов.
6. **Сериализация — scene-centric, не project-centric.** Внутренние файлы могут сохранять relative paths, внешние assets остаются абсолютными; нет manifest/asset IDs/package export и атомарного сохранения.
7. **Отмена I/O не отменяет вычисление.** Дроп канала прекращает получение результата, но worker продолжает parse до завершения.
8. **У GPU import нет прогресса/инкрементального commit.** CPU parsing асинхронный, но создание GPU ресурсов и restore выполняются в host-пути.
9. **Undo сохраняет полные clones `World`.** История ограничена 32 шагами по количеству, не по байтам; для очень больших сцен расход памяти может быть высоким.
10. **Минимальный GPU feature floor узок.** `Renderer::new` завершается ошибкой, если адаптер не поддерживает 18 sampled textures на fragment stage; fallback pipeline сейчас отсутствует.
11. **Rendering features не образуют настраиваемый graph.** Порядок passes фиксирован в `state/passes.rs`; пока это приемлемо, но новые post-effects увеличат связанность.
12. **Нет замеров стоимости импорта по стадиям.** GLTF image preparation использует Rayon, но текущий профиль рендеринга не показывает read/decode/mipmap/upload раздельно.
13. **CI подтверждает Windows build, а не все платформы.** Запуск wgpu GPU smoke отделён от hosted CI; это правильно для GPU-тестов, но поддерживаемые OS/backend не зафиксированы матрицей.

## 4. Renderer: текущее состояние и оценка

| Возможность | Факт реализации | Оценка / ограничение |
|---|---|---|
| Forward / Deferred | Forward only; один основной opaque shading pass | Правильная простая база при текущем потолке в 16 local lights. Deferred сейчас не доказан как улучшение и осложнит MSAA, прозрачность, glass и слабые адаптеры. |
| PBR | Cook–Torrance GGX direct lighting; metallic-roughness и specular-gloss workflow; unlit; normal/occlusion/emissive | Существенно реализовано. Не означает полную совместимость со всеми glTF material extensions. |
| HDR / tone mapping | Rgba16Float scene color и ACES postprocess | Реализовано; HDR presentation/display pipeline не подтверждён. |
| Environment lighting | Equirectangular HDR/EXR, diffuse convolution, GGX prefilter mips, BRDF LUT | IBL реально реализован. Предобработка выполняется CPU-алгоритмами в background worker; её latency на крупных HDR не измерялась и должна быть профилирована. |
| Direct lights | Directional key + fill; максимум 16 локальных point/spot lights | Шейдер перебирает каждый активный light для затеняемого фрагмента. Это понятный потолок для небольшого числа источников, не решение для сотен/тысяч lights. |
| Shadows | 4096 directional depth map; максимум 4 spot-shadow layers по 2048; 2/4/8/16-tap PCF; cache | Реализовано. Нет CSM; directional fit строится под сцену, а при skinned shadow caster используется fallback matrix. Point-light shadows отсутствуют. |
| MSAA | Адаптерные 1/2/4/8 возможности, HDR MSAA resolve; UI показывает поддерживаемые уровни | Реализовано с capability fallback. Это forward MSAA, не temporal antialiasing. |
| Post-processing | ACES tone mapping, outline, screen-space glass refraction | Bloom, SSAO/GTAO, TAA, SSR, fog и color grading отсутствуют. Glass — экранное приближение, не ray tracing; объекты за пределами буфера отражения не видны. |
| Frustum culling | Sphere-vs-frustum на CPU для non-skinned objects | Не отсекает skinned meshes; нет occlusion/Hi-Z. Shadow casters вне camera frustum должны попадать в shadow prep. |
| Batching / instancing | Opaque/shadow grouping по mesh/material, instance buffer; transparent sort back-to-front | Уже работает; transparent draw calls растут по количеству объектов. Полной GPU-driven command generation нет. |
| GPU resource management | Renderer владеет Vec GPU meshes/materials и создаёт bind group на материал; динамические instance/skin/morph-weight buffers увеличиваются по capacity, общая morph delta база обновляется при asset import/repack | Нет registry/cache с общим budget, reference counts или texture dedupe. Morph delta storage ограничен binding limit; необходимо измерить фактическое потребление прежде чем выбирать дальнейшую архитектуру. |
| Texture management | Mips, texture dimension/byte budgets импорта, форматирование каналов/UV | Ограничения заданы в основном per import; нет глобального streaming/eviction и независимого sampler/material resource model. |
| Shader architecture | WGSL источники и layout/pipeline creation в `renderer/pipeline.rs`; shader проходит naga validation в тесте | Один крупный shader module и тесная связь с Rust uniform layout. Нужны contract tests и локальные shader modules по pass/material families; массовый rewrite не нужен. |
| Transparency | Alpha mask/blend, отдельный back-to-front pass; отдельный glass transmission pass | Alpha sorting не решает пересечение/циклические поверхности. Для glass используется копия screen color. |
| glTF rendering | PBR textures/extensions, UV 0–3, texture transform, skins, morphs, emissive, transmission/volume/clearcoat/spec-gloss | Sheen и glTF sampler properties не подтверждены/не реализованы. Приём расширений ограничен явным allowlist. |

### Рекомендуемые графические технологии

| Технология | Польза | Сложность | Совместимость | Решение |
|---|---|---:|---|---|
| GPU instancing | Снижает draw calls для одинаковых mesh/material | Уже реализовано | Высокая | Не дублировать. Измерить долю transparent draw calls и стоимость CPU repack. |
| Bloom | Небольшой заметный эффект для emissive/HDR сцен | M | Высокая; нужны дополнительные downsample/blur passes | Первая post-effect после базового pass API и GPU baseline. |
| GTAO / SSAO | Улучшает контактное затенение | M–L | Требует depth texture sampling, реконструкции/нормалей, нескольких проходов; MSAA depth resolve нужно решить | Полезно для статичных сцен, но только после screen-space pass и image regression fixture. GTAO предпочтительнее простого шумного SSAO при наличии бюджета. |
| Cascaded Shadow Maps | Стабилизирует детализацию directional shadows в широких outdoor сценах | L | Совместимо с текущим forward shadow sampling, требует каскадных матриц и выбора cascade в WGSL | Делать после подтверждения артефактов текущего fit на большой camera coverage; тестировать receiver coverage и стабильность при движении камеры. |
| LOD | Сокращает vertex cost для дальних mesh | M–L | Хорошо сочетается с имеющимися MeshId/instancing; нужны LOD metadata и screen/distance selection | Выше по приоритету, чем deferred, когда профили покажут vertex-bound scenes. |
| Clustered/Forward+ lighting | Убирает потолок простого перебора local lights и лучше масштабирует lights | L | Переиспользует forward BRDF; потребуется compute/CPU light clustering и GPU buffers | Не нужно при лимите 16. Добавлять при продуктовой потребности >16 lights; сначала прототип с одинаковым benchmark и явным fallback на адаптеры без нужных возможностей. |
| Deferred rendering | Выгоден при большом числе lights/дорогом overdraw | XL | Существенно затрагивает pipeline, MSAA, transparency, glass, G-buffer formats и мобильные/старые GPUs | Не рекомендован сейчас. Forward+ ближе к текущему дизайну и менее разрушителен. |
| TAA | Высокое качество сглаживания и потенциальный performance win при низком render scale | L–XL | Нужны motion vectors, temporal history, jitter, disocclusion handling и camera cut resets | Отложить: MSAA уже есть, а motion-vector path отсутствует. |
| SSR | Улучшает локальные отражения | L | Screen-space ограничения и depth/color history; уже есть IBL как fallback | Не приоритет; сначала доказать видимые IBL deficiencies на сценах и выполнить pass framework. |
| Occlusion culling | Сокращает отрисовку закрытой геометрии | M–L | Нужны Hi-Z/occlusion queries и latency handling; CPU scene scan всё равно остаётся | Откладывать до профилей с крупной окклюзией. Проверить overhead/benefit, иначе не включать. |
| GPU-driven rendering | Снижает CPU submission/culling overhead при огромных сценах | XL | Нужны indirect draw/compute capability tiers, GPU scene data и диагностируемый fallback | Не оправдано до оптимизации CPU path и устойчивой asset registry. |
| Volumetric fog | Атмосферный эффект | L–XL | Дополнительные 3D buffers/compute и значительная GPU стоимость | Отложить; не фундаментальная функция и не первая ценность движка. |
| Image-Based Lighting | Физически мотивированный ambient/reflections | Уже реализовано | Хорошая совместимость с forward PBR | Развивать quality/perf и load latency; не проектировать IBL заново. |

## 5. Scene, World, Engine и Asset Management

### Scene / World / Entity

Фактическая модель — `World` с плотными `Vec<RenderObject>` и `Vec<ModelGroup>`, ID → index maps, standalone objects, model ownership, parent-node hierarchy и отдельным массивом `LocalLight`. Удаление выполняет `swap_remove`; публичные monotonic IDs не переиспользуются, поэтому сами ID не алиасятся на новые объекты. Есть dirty/cache-пути для world matrices, parent-cycle validation, reparent preserving world transform и тесты этих инвариантов.

Это **не ECS**: `RenderObject` объединяет render mesh/material, трансформ, skin/morph state и asset source. Фундамент подходит для editor-renderer сцен и модели «узел + renderable», но gameplay-компоненты и независимые системы симуляции некуда естественно добавлять без роста `World`/`RenderObject`.

Не нужно вводить крупную ECS до появления physics/scripts/gameplay. До этого можно определить небольшой typed component storage API только при конкретном втором/третьем потребителе, сохранив текущие `ObjectId` и публичный фасад адаптером.

### Asset management

`ParsedAsset` отделяет CPU parse от `LoadedAsset`; GPU upload добавляет ресурсы в `Renderer.meshes/materials`; объекты хранят индексные IDs и `AssetSource(path, instance_index)`. `retain_scene_assets` remap-ит индексы ресурсов, оставляя built-ins и ресурсы, упомянутые восстановленной сценой. Это работает для текущего desktop процесса, но усложняет долго живущий runtime, совместное использование ресурсов, hot reload, несколько сцен и стабильные ссылки.

Рекомендуемая эволюция: `AssetId` (проектный persistent ID) + typed runtime handle с generation; CPU asset database/cache отдельно от GPU residency; один явный owner, один load state machine и reference tracking; scene format с migration от path references. Не добавлять streaming/eviction до измерения реального footprint и политики «кто держит asset».

## 6. Scene format и I/O

- `src/scene/io.rs` ограничивает JSON scene до 8 MiB, 100 000 объектов, 256 уникальных model files, 1 000 групп, 16 local lights и четырёх shadow-casting spotlights; данные трансформов, lights, animation и renderer settings проверяются.
- Scene JSON version 10; `load_scene` мигрирует входные версии 1–9, нормализует asset paths относительно папки сцены и CPU-parses unique model files.
- Scene save хранит внутренние paths относительно scene directory; за пределами directory — абсолютные пути. Копирование одного JSON в другой каталог поэтому не гарантирует переносимость.
- `SceneFile::write` напрямую вызывает `fs::write`; crash-safe temp+rename не обнаружен.
- Worker queue разрешает только один job и отдаёт `Pending/Completed/Failed`; прогресс стадий и cooperative cancel token отсутствуют. Сброс active receiver не прерывает работу потока.
- GPU assets добавляются в renderer в процессе восстановления; при ошибке ресурсы, добавленные после исходного counts, truncate-ятся. Загрузка GPU не распараллелена по кадрам и не показывает upload progress.

Направление — не переписывать JSON формат в бинарный без причин, а добавить проектный manifest/IDs, atomic write, понятную политику внешних файлов, staging/commit GPU upload и backward-compatible migrations.

## 7. Animation System

Реально реализованы чтение glTF skeleton/skins, STEP/LINEAR/CUBICSPLINE channels, quaternion slerp/interpolation, morph-weight sampling, cross-fade двух clips, runtime clip controls, playback persistence (без текущего времени/незавершённого blend), optional keyboard mapping и применение pose к node hierarchy. Sampling buffers reuse-ятся внутри загруженной модели.

Отсутствуют граф переходов, условия/parameters, layer masks, additive blending, root-motion extraction, retargeting, animation events, timeline authoring и crowd/GPU animation. Это **рабочий базовый importer/player**, а не полноценная character animation система.

Первый блокер — независимость morph weights для разделяемой геометрии (P0). Затем — импорт/сохранение тестов для root motion или state machine только в случае конкретного gameplay/editor потребителя. Timeline и visual graph идут после существования editor undoable commands и asset identity.

## 8. Editor

**Есть:** четыре вкладки Scene/Lights/Animation/Render, scene hierarchy и selection, import model, open/save, inspector для name/transform/parent, local lights authoring, animation playback/morph sliders, renderer settings, ограниченный material inspector, viewport picking/marquee/multi-selection, transform gizmos, overlay, undo/redo до 32 world/render snapshots.

**Нет:** Content Browser/asset database, thumbnails/previews, material assets/editor, animation timeline, prefab editor, dockable layout, multi-viewport, command palette, user hotkey maps и scene templates.

| Функция | Ценность | Приоритет / зависимости |
|---|---|---|
| Content Browser + поиск/фильтр | Убирает работу через диалог файлов и делает assets видимыми | Высокий UX ROI после project Asset Database и manifest |
| Asset Preview | Быстрый просмотр модели/текстуры/HDR/material до добавления | Высокая ценность; требует preview render target и asset type/metadata |
| Material Editor | Важен для PBR authoring, но нынешний UI меняет только roughness/metallic | После serializable shared Material Assets, не поверх текущих positional indices |
| Undo/Redo memory policy | На больших World snapshot cloning может быть дорогим | Раньше, чем сложные authoring tools; команда/дельта записи и измерение памяти |
| Scene templates / Prefab editor | Повторное использование составных hierarchy/model objects | После stable asset IDs и prefab-compatible scene references |
| Animation timeline | Более точный authoring/inspection keyframes | После animation asset ownership и undoable timeline commands |
| Dockable panels / multi-viewport | Удобство и масштабируемость workspace | Средний/низкий приоритет; нынешний набор вкладок закрывает базовый inspector workflow |
| Gizmo improvements | Улучшает основное редактирование сцены | Делать по UX feedback; базовые move/rotate/scale и multi-transform уже есть |
| Drag & Drop / command palette / hotkey maps | Ускоряет navigation и команды | После Content Browser/command registry; не блокируют engine core |

## 9. Missing Systems: необходимость, фундамент и зависимости

| Система | Нужна ли универсальному движку | Что уже есть | Изменения / новые модули и зависимости |
|---|---|---|---|
| ECS / Component System | Да, если цель — gameplay/general-purpose; не срочно для текущего renderer/editor | `World`, stable ObjectId, groups, RenderObject, LocalLight | Эволюция `scene/world.rs`, API entity/component, `src/ecs/` или минимальная component registry. Сначала определить lifecycle/ownership; затем physics, scripts, audio и particles. Не переписывать World без этих потребителей. |
| Prefab System | Да, для повторного использования объектов/сцен | Duplicate object/model subtree; scene hierarchy | Новый prefab asset/schema/editor; `scene/io.rs`, World identity, Asset DB, overrides и nested instances. Требует stable asset/entity IDs и clear override serialization. |
| Material System | Да, но фундамент уже есть частично | `MaterialParams`, renderer materials, glTF import, roughness/metallic editor | Выделить project material asset, persistent IDs, shared/instance overrides, serialization и Material Editor. Изменить renderer/assets, material, scene/io, editor/render. Зависит от Asset DB. |
| Advanced Animation / State Machine | Для character/gameplay-heavy engine; не для каждой сцены | glTF sampler, skeleton, morph, crossfade, basic controls | Новые animation graph/state machine, parameters/events/layers/root motion; изменить engine/world/editor, asset references. Сначала morph correctness и gameplay update lifecycle. |
| Physics | Да для игрового engine, нет для viewer/render engine | Transform, fixed limits/scene data, no collision solver | Новый physics adapter/module с выбранной library (например Rapier/Avian после платформенной проверки), collider/body components, fixed timestep, sync/queries. Зависит от entity/component model и transform authority. |
| Audio | Да для runtime engine | Нет подтверждённого audio code/dependency | Audio device/runtime, asset loading, emitter/listener components, spatial attenuation, editor controls. Зависит от asset IDs и World lifecycle; optional backend dependency решать отдельно. |
| Particle System | Высокая ценность для real-time visuals, не первый блокер | Renderer batching и compute-capable wgpu abstractions, но отдельной системы нет | CPU emitter/system как MVP; GPU particles только по профилям и adapter tiers. Нужны emitter assets, serialization, lifecycle, renderer integration, bounds/culling. |
| Terrain | Нужен для outdoor/world-building продуктов, иначе optional | Mesh importer/render path, transform, shadows | Terrain data/tiles, heightfield import, LOD/streaming, editor brush. Зависит от asset registry, LOD, culling и resource budget. |
| Scripting API | Нужен для универсального игрового engine | Публичный `Engine` facade, commands, World APIs | Сначала stable runtime/entity/component and command/event API; затем выбрать embedded language/ABI (не добавлять до выбора use case). Новые script runtime, binding layer и lifecycle tests. |
| Plugin Architecture | Полезна, но не фундаментальна до стабилизации API | Модульная Rust структура, dependency injection отсутствует | Versioned plugin interface, registration lifecycle, capability boundaries. Не экспортировать unstable Rust ABI; рассматривать WASM/C ABI только после scripting API/version policy. |
| Asset Database | Да, один из самых важных недостающих core systems | CPU parse/upload facade, `AssetSource` paths, Vec resource arrays | Новый project asset index, persistent IDs, import metadata/cache, dependency tracking, thumbnail/status pipeline. Затрагивает scene paths, renderer resources, Editor browser, project packaging. |
| Scene Streaming | Нужно для миров больше одной загруженной сцены | Async scene parse, ограничения объектов/assets | Новые cell/streaming state, dependency-based asset loading, async GPU upload, visibility/request policy. Зависит от Asset DB, resource budget и transform/culling model. |
| Navigation | Нужна только игровым сценам с AI | Нет navigation/collision data | Navmesh generation/runtime/query system, baking tools and debug view. Physics/geometry metadata и asset import прежде. |
| Procedural Geometry | Полезно для editor/tools/runtime generation | Mesh GPU upload/from slices; нет general procedural API | CPU mesh builder API и validation; позже GPU generation. Зависит от safe GPU resource ownership и scene handles. |
| Visual Scripting | Не фундаментальна | Нет | Высокая стоимость поддержания node UX/debugging; только поверх stable scripting/command API и реального пользовательского запроса. |
| Shader Graph | Не фундаментален, но полезен для artist workflow | WGSL pipeline и editable PBR parameters | Material graph schema, shader code generation, compiler diagnostics/cache; зависит от Material Assets, shader module contracts и stable renderer pipeline. Не делать до asset/material model. |

## 10. Performance & Scalability

### Поддерживаемость по workload (кодовая оценка, не benchmark-результат)

| Сценарий | Что подтверждено кодом | Ограничение / чего не утверждаем |
|---|---|---|
| Сотни объектов | Городская fixture описана как 758 objects; World/vector batching покрыты тестами | Сам факт загрузки fixture не измеряет GPU FPS/latency. |
| ~1k objects | README описывает stress fixture на 1 167 objects; renderer обход, culling, batch counters есть | В этом аудите профайл сцены не запускался; стабильный frame time не заявляется. |
| 10k/100k одинаковых объектов | CLI может генерировать synthetic grid этих размеров; есть метрики CPU/GPU | Это не доказательство, что весь editor/render path сохраняет responsiveness; GUI hierarchy/undo также надо проверить. |
| Много draw calls | Opaque GPU instancing группирует одинаковые mesh/material | Разнообразие materials/meshes увеличивает batches; transparent остаётся сортируемым per-object work. |
| Много lights | Сцена ограничена 16 total local lights и 4 shadow spots | Это явный функциональный потолок, не performance result. |
| Большие textures | glTF: dimension/converted image/mipmap budgets; OBJ: dimension, raw и mip budgets | Per-import limits не ограничивают весь GPU residency нескольких assets и не гарантируют качество после downscale. |
| Большие glTF | Читаются primitives, UV sets, morphs, skins, images и animation channels; image prep использует Rayon | Whole file/buffers/geometry CPU memory не представлены единым project-wide budget; предельные rigs требуют тестов max storage limits. |
| Большие animation rigs / много animated models | Skin matrices пакуются в storage buffer с лимитом устройства; pose sampling переиспользует часть CPU buffers | Morph upload общий для mesh и CPU; skinned meshes не frustum-culled; crowd/GPU animation отсутствуют. |
| Много одновременно загруженных assets | Scene принимает до 256 разных model files; ресурсов несколько Vec и удерживаются до remap/truncate | Нет streaming/eviction; не измерен общий GPU memory footprint. |

### Что измерять и как

1. Сохранить baseline для release build с commit, target triple, compiler, GPU vendor/device/driver, backend, размером окна, scene hash, render settings, warmup и повторениями.
2. Иметь два класса тестов: deterministic CPU micro/scene benchmarks (1k/10k/100k одинаковых и разнородных объектов, hierarchy, lights, animation) и GPU captures на именованном адаптере. Не смешивать показатели разных GPU.
3. Использовать текущие `RenderTimings`, timestamp pass samples, JSON median/p95 и `renderer-smoke.ps1`; добавить sampling/metadata, не создавать второй несвязанный profiler.
4. Добавить отдельные stage timings для asset path: file read, decode, geometry conversion/normals/tangents, image resize/mips, validation, GPU upload/commit; записывать размеры входа/выхода и бюджет.
5. Сравнивать только один изменённый параметр за раз, одинаковые сцены/разрешение/build/device; использовать повторные captures и median/p95, сохранять сырые samples.
6. Начинать с визуальной correctness checks (smoke scene, PBR fixture, animation/morph fixture) и проверять, что измерительный профиль содержит применённые фактические settings.
7. Не ставить абсолютные FPS threshold в shared CI. Hosted CI оставить на compile/tests/static validation; GPU checks — на фиксированном dedicated runner или вручную, с именованным GPU и артефактами.

## 11. Приоритизированный backlog

Сложность: S / M / L / XL — относительный инженерный размер, не календарная оценка. Все критерии готовы к проверяемому PR и не предполагают изменения публичного API без миграционного адаптера.

### P0 — Critical

#### P0-01. Сделать morph-target deformation независимой на экземпляр — выполнено

- **Проблема:** устранена. Frame preparation больше не вызывает CPU morph deformation и не записывает результат в общий `Mesh.vertex_buffer`/`tangent_buffer`.
- **Почему необходимо:** до исправления это нарушало корректность уже реализованной morph-target функции и создавало CPU копирование/queue uploads каждый кадр при активных morph weights.
- **Что сделано:** target-major morph delta storage (position/normal/tangent) и compact per-instance weight ranges; morph metadata передаётся через storage-view `InstanceRaw`, не используя дополнительные vertex attribute locations. Shader применяет morph targets до skinning; используются исходные indexed vertices и instance ranges; общие bind groups пересоздаются при buffer growth.
- **Затрагивает:** `src/renderer/mesh.rs`, `src/renderer/state.rs`, `src/renderer/state/frame.rs`, `src/renderer/batching.rs`, `src/renderer/pipeline.rs`, `src/renderer/resources.rs`, `src/renderer/assets.rs`, `src/renderer/state/passes.rs`.
- **Новые модули:** не потребовались.
- **Зависимости:** нет; scene format и публичный Engine API сохранены.
- **Сложность / приоритет:** L / Critical (исходный release blocker для независимого morph editing; закрыт).
- **Готовность:** подтверждено CPU regression tests и shader validation; данные не пересчитываются на CPU per vertex, а ограничения storage buffers валидируются по limits адаптера. GPU image/readback fixture не добавлена; визуальная проверка не подтверждена.
- **Тесты:** unit tests проверяют packing targets, indexed delta addressing, разные веса экземпляров одного mesh, сохранение batching, сосуществование morph/skin metadata и edge cases. Отдельная GPU image/readback smoke остаётся для последующего выполнения на совместимом адаптере.
- **Статус проверки:** все обязательные проверки прошли: fmt check, check all targets/features, tests (157 library + 201 binary), Clippy с `-D warnings` и `git diff --check`. Baseline renderer smoke прошёл на NVIDIA GeForce GTX 650, но не проверяет визуально morph deformation. GPU image/readback regression не выполнялась.

### P1 — Core Engine

#### P1-01. Ввести Asset Database и устойчивые typed handles

- **Проблема:** индексы `MeshId`/`MaterialId` зависят от позиции в renderer vectors и могут remap-иться при scene restore; path/index хранится в каждом asset source.
- **Почему необходимо:** Prefab, project browser, hot reload, multiple scenes и streaming нуждаются в стабильной identity/ownership, а не ad hoc append/truncate.
- **Что есть:** `ParsedAsset`/`LoadedAsset`, AssetSource path+instance, retain/remap при restore.
- **Затрагивает:** `src/core.rs`, `src/scene/entity.rs`, `src/scene/world.rs`, `src/renderer/assets.rs`, `src/renderer/state.rs`, `src/scene/io.rs`, `src/engine.rs`.
- **Новые модули:** `src/assets/{id,database,import}.rs` или эквивалент; разделить persistent AssetId от runtime generational handle и GPU object.
- **Зависимости:** P0-01 не блокирует; P1-02/P1-03 и editor browser зависят от контрактов ID.
- **Сложность / приоритет:** XL / High.
- **Готовность:** asset ID переживает reload/reorder; stale handle отвергается; одинаковый импорт не дублирует запись без намеренного fork; restore не ломает внешние ссылки; GPU residency считается по bytes.
- **Тесты:** generational stale-handle tests; asset reimport/rename/reload; scene restore remap regression; shared texture/material references.

#### P1-02. Сделать I/O jobs отменяемыми, наблюдаемыми и с staged GPU commit

- **Проблема:** одна queue принимает только один job; `cancel()` drop-ит receiver, а worker продолжает выполнять parser. Нет стадий/прогресса; GPU upload выполняется синхронно в host path.
- **Почему необходимо:** большие модели/сцены способны блокировать редактор при upload и потреблять ресурсы после отмены.
- **Что есть:** `IoJobKind`, status/poll/result/error, background parse threads, transactional truncation при failed scene restore.
- **Затрагивает:** `src/io_jobs.rs`, `src/engine.rs`, `src/app.rs`, `src/renderer/assets.rs`, `src/renderer/state.rs`, import UI в `src/editor/`.
- **Новые модули:** job state/progress event types и upload staging/commit queue; thread pool только если замеры показывают пользу.
- **Зависимости:** P1-01 желательно зафиксировать до параллельных asset requests; независимый progress API можно сделать раньше.
- **Сложность / приоритет:** L / High.
- **Готовность:** cancel token проверяется в parse stages; завершенный/отмененный worker не оставляет GPU assets; progress/error видно в UI; frame upload budget ограничен или явно staged.
- **Тесты:** cancel до/во время parse; worker panic/error; повторный job после cancel; renderer resource rollback; UI progress state transitions.

#### P1-03. Ввести project manifest и переносимую упаковку сцены

- **Проблема:** внешний asset path может сохраняться абсолютным, scene JSON сам по себе не переносит файлы; сохранение — прямой `fs::write`.
- **Почему необходимо:** для reproducible projects, командной передачи и build/export нужен project root, asset identity и понятные missing-file errors.
- **Что есть:** relative paths внутри scene directory, JSON version migrations 1–9 → 10, проверки resource counts и путей.
- **Затрагивает:** `src/scene/io.rs`, `src/scene/serialization.rs`, `src/scene/build.rs`, `src/app.rs`, `src/editor/panels/scene.rs`.
- **Новые модули:** project manifest/root resolver, asset reference resolver, package/export command.
- **Зависимости:** P1-01 определяет persistent IDs; не менять старый `.bse-scene` без миграции.
- **Сложность / приоритет:** L / High.
- **Готовность:** проект с relative refs открывается из нового каталога; export содержит зависимости; save пишет временный файл и атомарно заменяет целевой; старые сцены читаются без ручной конвертации.
- **Тесты:** v10 и legacy migrations; move/copy project; external dependency policy; interrupted/failed save не повреждает исходник.

#### P1-04. Довести benchmark metadata и измерение времени импорта

- **Проблема:** текущий renderer profile хорошо делит CPU/GPU render stages, но не импорт; воспроизводимости не хватает compiler/build/commit/backend/driver/build metadata.
- **Почему необходимо:** оптимизации renderer/importer и сравнения устройств иначе нельзя корректно приписать изменению кода.
- **Что есть:** CLI repeat captures, per-run JSON, scene/settings/adapter name, CPU/GPU medians+p95, PowerShell smoke с фактической проверкой settings.
- **Затрагивает:** `src/editor/mod.rs` (ProfileLog), `src/app.rs`, `src/renderer/timing.rs`, `src/renderer/gltf.rs`, `src/renderer/mesh.rs`, `src/renderer/assets.rs`, `scripts/renderer-smoke.ps1`, README.
- **Новые модули:** импорт stage timer/structured event collector; расширение versioned profile schema.
- **Зависимости:** независим; baseline желательно получить до P2 hot-path optimization.
- **Сложность / приоритет:** M / High.
- **Готовность:** профили содержат schema, commit/build mode, OS/backend/device identifiers, scene hash и stage timings; summaries сохраняют raw samples и фактическую конфигурацию; существующие JSON consumers имеют migration/version handling.
- **Тесты:** profile schema round-trip; median/p95/empty sample behavior; importer timer stages на OBJ/glTF fixtures; smoke script schema validation; сравнение не задаёт фиктивный FPS floor.

### P2 — Rendering

#### P2-01. Снизить повторную CPU scene preparation по результатам baseline

- **Проблема:** каждый кадр пересчитывает matrices всех объектов и формирует transient batches/instances; скелетные объекты не cull-ятся; CPU upload может стать bottleneck до GPU.
- **Почему необходимо:** главный путь к масштабированию 1k → 10k/100k объектов, если профили подтвердят CPU-bound поведение.
- **Что есть:** World matrix cache/dirty marks, sphere frustum culling, opaque GPU instancing, CPU timing counters.
- **Затрагивает:** `src/scene/world.rs`, `src/renderer/state/frame.rs`, `src/renderer/culling.rs`, `src/renderer/batching.rs`, `src/renderer/types.rs`.
- **Новые модули:** persistent render proxy/dirty range queue и, при обосновании, spatial index. Не вводить thread parallelism до измерения.
- **Зависимости:** P1-04.
- **Сложность / приоритет:** L / High.
- **Готовность:** неизменившаяся сцена не строит лишние transforms/batches; dynamic objects остаются актуальны; culling сохраняет off-screen shadow casters; CPU p95 улучшается на фиксированных сценах без роста draw count/визуальных ошибок.
- **Тесты:** transform invalidation; frustum boundary; shadow caster за экраном; baseline A/B на 1k/10k/100k; GPU image smoke.

#### P2-02. Добавить LOD metadata и runtime selection

- **Проблема:** один Mesh path используется на всех расстояниях; нет LOD representation.
- **Почему необходимо:** сокращает vertex/fragment cost для крупных mesh-heavy сцен без смены всего renderer design.
- **Что есть:** Mesh bounds, distance/camera data, per-mesh batching и asset parser.
- **Затрагивает:** `src/renderer/mesh.rs`, `src/renderer/state/frame.rs`, `src/renderer/assets.rs`, `src/scene/entity.rs`, scene schema.
- **Новые модули:** LOD asset metadata/import validation и per-instance LOD selection.
- **Зависимости:** P1-01, P1-04; желательно P2-01.
- **Сложность / приоритет:** L / Medium.
- **Готовность:** authored/generated LOD выбирается стабильно по projected size; тени/outline используют предсказуемый LOD; переходы не мерцают; unsupported assets работают как LOD0.
- **Тесты:** LOD selection thresholds/hysteresis; persistence/import; GPU profile на сложной model scene; screenshot comparison.

#### P2-03. Ввести минимальную последовательность postprocess passes и добавить Bloom

- **Проблема:** ACES/outline/glass находятся в фиксированной последовательности; новые эффекты будут добавлять межзависимости и лишние copies.
- **Почему необходимо:** сначала создать минимальный pass contract, затем реализовать один полезный HDR эффект; не строить абстрактный граф раньше потребности.
- **Что есть:** HDR scene color/output textures, linear fullscreen tone-map pass, GPU timing slot для postprocess.
- **Затрагивает:** `src/renderer/state/passes.rs`, `resources.rs`, `pipeline.rs`, `state.rs`, `types.rs`, Render settings/UI и scene serialization.
- **Новые модули:** простой ordered postprocess pass descriptor/settings; Bloom downsample/blur/upsample resources/shaders.
- **Зависимости:** P1-04; по GPU resources учесть MSAA resolve.
- **Сложность / приоритет:** M / Medium.
- **Готовность:** Bloom включается отдельно и сохраняет HDR energy до tone mapping; выключенный эффект не добавляет pass; GPU cost и разрешение цепочки видны в профиле.
- **Тесты:** shader/layout validation; render-target resize/MSAA path; deterministic image fixture HDR emissive; GPU smoke на supported adapter.

#### P2-04. Capability tiers для material texture bindings

- **Проблема:** запуск требует как минимум 18 sampled textures на fragment stage; иначе renderer initialization завершается ошибкой.
- **Почему необходимо:** определяет, на каких GPU движок вообще работает, и ограничивает возможность позиционирования как portable wgpu engine.
- **Что есть:** явная device-limit проверка; импортёр уже знает материал texture channels и default maps.
- **Затрагивает:** `src/renderer/state.rs`, `pipeline.rs`, `resources.rs`, `material.rs`, `assets.rs`, README/CI.
- **Новые модули:** adapter capability profile и fallback material binding/pipeline variant; сначала рассмотреть совместное хранение/texture arrays в рамках wgpu feature limits.
- **Зависимости:** baseline hardware inventory из P1-04; Asset Database облегчает dedup, но не обязательна.
- **Сложность / приоритет:** L / High.
- **Готовность:** low-tier path не падает при недостатке limits; feature degradation/logging явны; PBR maps, которые не помещаются, получают документированный fallback.
- **Тесты:** искусственные capability tiers; shader pipeline creation; supported/unsupported fixture; GPU smoke на минимальном целевом адаптере.

#### P2-05. Добавлять GTAO/CSM/Clustered Forward по подтверждённой потребности

- **Проблема:** отсутствуют screen-space AO, cascaded directional shadows и light scaling выше 16 lights.
- **Почему необходимо:** визуальный и масштабный прирост актуален только для сцен, где текущие ограничения наблюдаются.
- **Что есть:** forward PBR/IBL, depth pass, fixed directional shadow map, 16 local light uniforms, GPU pass timings.
- **Затрагивает:** `src/renderer/pipeline.rs`, `resources.rs`, `state/frame.rs`, `state/passes.rs`, renderer settings, profile scenes.
- **Новые модули:** depth-readable/G-buffer-like intermediate только по необходимости; GTAO pass, CSM data, либо Forward+ light grid — отдельными change sets.
- **Зависимости:** P1-04; P2-03 для postprocess pass; выбрать только технологию, нужную workload-у.
- **Сложность / приоритет:** GTAO L / Medium; CSM L / Medium; Forward+ L–XL / Medium после снятия 16-light cap.
- **Готовность:** image correctness, explicit GPU time/memory delta, fallback для слабых adapters; выключение не меняет legacy rendering.
- **Тесты:** synthetic depth/light scenes, camera movement/cascade stability, multi-light reference, MSAA/resize regression и GPU A/B. Не объединять эти три технологии в один PR.

#### P2-06. Передавать morph weights per-instance на GPU

- **Проблема:** P0 fix может потребовать data path beyond shared vertex mutation; все animated copies должны сохранять правильные позиции, нормали и касательные.
- **Почему необходимо:** GPU morph deformation масштабирует лучше и исключает повторное копирование исходного vertex set на CPU для каждой копии.
- **Что есть:** CPU target deltas, GPU skin storage buffer и InstanceRaw per-instance offsets — полезный prior art.
- **Затрагивает:** `src/renderer/mesh.rs`, `batching.rs`, `state/frame.rs`, `pipeline.rs`, `assets.rs`.
- **Новые модули:** morph target GPU buffer/bindings/weight range; согласовать limits вместе с skin buffer.
- **Зависимости:** P0-01. Конкретный CPU/GPU hybrid выбирать после фикса и профиля.
- **Сложность / приоритет:** XL / High для большого числа morph instances; иначе можно оставить корректный CPU fallback.
- **Готовность:** target weights передаются на instance; out-of-range/large target counts возвращают понятную ошибку/fallback; skin+morph output совпадает с CPU reference.
- **Тесты:** shader/unit layout, target count and limit handling, same-mesh two-weight GPU regression, performance fixture без заранее заданного FPS.

### P3 — Editor

#### P3-01. Перейти от неограниченного по байтам World snapshots к delta-based undo

- **Проблема:** 32 полных `World` clones; 32 — ограничение операций, а не памяти.
- **Почему необходимо:** крупные scenes/skin/morph arrays делают undo footprint непредсказуемым.
- **Что есть:** undoable scene commands, atomic edit clone, existing command tests.
- **Затрагивает:** `src/editor/history.rs`, `editor/mod.rs`, `app.rs`, `scene/world.rs`.
- **Новые модули:** typed reversible edit/command records и byte accounting.
- **Зависимости:** сохранить текущую undo semantics; P1-01 полезен для редактирования стабильных IDs.
- **Сложность / приоритет:** L / Medium.
- **Готовность:** лимит выражен bytes + count; continuous gizmo drag остаётся одним step; undo/redo не теряют selection/render settings и не вызывает ID reuse.
- **Тесты:** add/delete/reparent/material/light/multi-transform round trip; memory accounting; history limits; failed edit atomicity.

#### P3-02. Создать Content Browser и Asset Preview

- **Проблема:** доступ к моделям — через file dialog; нет asset metadata, thumbnail, preview/reimport state.
- **Почему необходимо:** максимальный everyday UX uplift для import-centric workflow.
- **Что есть:** async parse entry points, AssetSource path, meshes/material labels, egui panel architecture.
- **Затрагивает:** `src/editor/mod.rs`, `panels/scene.rs`, `app.rs`, `renderer/assets.rs`.
- **Новые модули:** `editor/panels/assets.rs`, thumbnail cache, search/filter, asset preview target.
- **Зависимости:** P1-01 и P1-03.
- **Сложность / приоритет:** L / High.
- **Готовность:** browse/search/filter project assets, preview supported formats, import progress/errors; no implicit duplicate upload.
- **Тесты:** asset index refresh/reimport; preview format errors; async state; UI command integration.

#### P3-03. Сериализуемые Material Assets и полноценный Material Editor

- **Проблема:** текущий inspector меняет только roughness/metallic существующего renderer material; нет самостоятельных материал-файлов и общих параметров override.
- **Почему необходимо:** PBR editing — естественный продолжатель уже существующего renderer/import pipeline.
- **Что есть:** широкий `MaterialParams`, glTF material import, texture mips, выбранный material inspector и per-object roughness/metallic scene values.
- **Затрагивает:** `src/renderer/material.rs`, `assets.rs`, `scene/io.rs`, `editor/panels/render.rs`, scene object references.
- **Новые модули:** material asset schema/load/save, texture slots and preview controls.
- **Зависимости:** P1-01, P1-03; использовать undo system из P3-01.
- **Сложность / приоритет:** L / High.
- **Готовность:** material asset имеет persistent ID; shared material edit и per-instance override различимы; все сохранённые значения round-trip; imported defaults не мутируют друг друга неожиданно.
- **Тесты:** schema migration, shared reference, instance override, texture missing path, undo/redo, render fixture.

#### P3-04. Добавить prefab instances и prefab editor

- **Проблема:** duplicate subtree копирует World objects/groups, но нет reusable template asset и override tracking.
- **Почему необходимо:** сцены должны переиспользовать повторяющиеся authored hierarchies без ручных copies.
- **Что есть:** group subtree duplication/reparent; scene hierarchy serialization.
- **Затрагивает:** `scene/world.rs`, `scene/io.rs`, editor hierarchy/commands, asset references.
- **Новые модули:** prefab asset/instance/override model и prefab editing view.
- **Зависимости:** P1-01, P1-03, P3-01.
- **Сложность / приоритет:** XL / Medium.
- **Готовность:** instance overrides сохраняются и не разрушают source template; обновление prefab отражается на instances; duplicate/new instance semantics documented.
- **Тесты:** nested prefab, override serialization, migration, undo, missing prefab asset.

### P4 — Advanced Systems

#### P4-01. Physics adapter и fixed-step simulation

- **Проблема:** отсутствуют collision, rigid bodies, queries и physics step.
- **Почему необходимо:** необходимая функция game engine, но не для текущего model viewer/editor.
- **Что есть:** transforms, World update и host dt clamp; physics API отсутствует.
- **Затрагивает:** `src/scene/world.rs`, `engine.rs`, `app.rs`, serialization/editor.
- **Новые модули:** physics world/adapter, body/collider component data, debug draw.
- **Зависимости:** component lifecycle (минимальная форма), fixed timestep policy, asset IDs для collider assets.
- **Сложность / приоритет:** XL / Medium.
- **Готовность:** deterministic fixed-step, interpolation to render, safe transform authority, editor body/collider controls, query API.
- **Тесты:** collision/joint/query deterministic unit tests; save/load; stress broadphase; optional headless CI.

#### P4-02. Animation State Machine и root motion

- **Проблема:** player управляет текущим clip и одной crossfade transition; нет graph conditions, events, layers или root-motion extraction.
- **Почему необходимо:** нужен только при character/gameplay workload, но после morph correctness станет естественным advanced extension.
- **Что есть:** `ModelAnimationPlayback`, clip sampling, cross-fade, keyboard controller.
- **Затрагивает:** `renderer/gltf/animation.rs`, `engine.rs`, `scene/world.rs`, Animation panel, scene schema.
- **Новые модули:** animation graph/state machine runtime, parameters/events, optional timeline.
- **Зависимости:** P0-01; component/lifecycle API; P3-01 для reversible authoring.
- **Сложность / приоритет:** XL / Medium.
- **Готовность:** deterministic transition conditions, interrupt policy, clip events and root motion semantics specified; backward compatibility with current clip playback.
- **Тесты:** graph transition edge cases, blend interruption, root motion accumulation/reset, saved graph and legacy clip scenes.

#### P4-03. Audio runtime

- **Проблема:** нет audio device, mixer, listener/emitter или audio assets.
- **Почему необходимо:** нужен игровым проектам, но не влияет на renderer/editor foundation.
- **Что есть:** World/scene path conventions only; audio dependency отсутствует.
- **Затрагивает:** Engine lifecycle, World/components, scene serialization, editor settings.
- **Новые модули:** audio backend abstraction, asset decode/cache, listener/emitter and spatial parameters.
- **Зависимости:** P1-01/03 и component API; выбрать crate/backend после target-platform matrix.
- **Сложность / приоритет:** L / Medium.
- **Готовность:** async load, playback lifecycle, spatial attenuation, device unavailable error/fallback; deterministic headless tests.
- **Тесты:** asset lifecycle, mixer control, scene round-trip, no-device behavior.

#### P4-04. Particles / Terrain / Navigation / Procedural Geometry — отдельные vertical slices

- **Проблема:** нет этих authoring/runtime domains; объединённая реализация была бы слишком широкой.
- **Почему необходимо:** выбирать лишь тот продуктовый use case, который появился после core/asset lifecycle.
- **Что есть:** mesh upload, renderer batches, transform/scene format; отдельных систем нет.
- **Затрагивает:** renderer, World components, scene schema/editor panels.
- **Новые модули:** один за раз: CPU particle MVP; terrain tiles/LOD; navmesh bake/query; procedural CPU mesh builder.
- **Зависимости:** P1-01, P1-03, P2-01/02; GPU particles — отдельно после adapter capabilities.
- **Сложность / приоритет:** L–XL / Low до выбора целевого продукта.
- **Готовность:** определённая use case scene, asset/runtime ownership, bounds/culling, editor controls, perf budget.
- **Тесты:** domain fixtures и serialization; CPU/GPU profile; visual smoke; do not gate all domains behind a single implementation.

#### P4-05. Scripting и versioned plugin surface

- **Проблема:** нет runtime scripting и plugin registration.
- **Почему необходимо:** нужен universal gameplay workflow; одновременно это большой долгосрочный API commitment.
- **Что есть:** public `Engine` facade, но no component/event/plugin lifecycle contract.
- **Затрагивает:** `lib.rs`, `engine.rs`, future ECS, command/event API, build/packaging.
- **Новые модули:** chosen script VM/bindings, script asset/runtime; plugin registry/version compatibility.
- **Зависимости:** P1-01, stable entity/component and event lifecycle. Не экспортировать unstable Rust ABI.
- **Сложность / приоритет:** XL / Low до stabilizing core.
- **Готовность:** documented script API, sandbox/lifecycle/error reporting, versioned plugin contract, packaging rules.
- **Тесты:** script compile/runtime/errors/hot reload; compatibility/version matrix; headless execution.

### P5 — Production Ready

#### P5-01. Зафиксировать поддерживаемые OS/backend/GPU capability tiers

- **Проблема:** единственный CI job — Windows; нет baseline hardware tier и текущий 18-texture floor блокирует некоторые GPU.
- **Почему необходимо:** «portable wgpu» не означает подтверждённую работу на каждой ОС/адаптере.
- **Что есть:** Windows CI на stable Rust; runtime capability checks; ручной GPU smoke.
- **Затрагивает:** `.github/workflows/ci.yml`, `Cargo.toml`, renderer initialization, README, smoke tooling.
- **Новые модули:** target matrix, fallback validation, optional dedicated GPU runner documentation.
- **Зависимости:** P2-04.
- **Сложность / приоритет:** M / High.
- **Готовность:** заявлены tested/target OS и minimum GPU tier; Linux/macOS compile/test jobs включены только для заявленных целей; GPU smoke хранит adapter metadata.
- **Тесты:** CI matrix checks, all features, script/scene validation; GPU artifact run отдельно, без нестабильного hosted FPS threshold.

#### P5-02. Project build/export, diagnostics и compatibility policy

- **Проблема:** нет project export/deployment workflow, API/version policy, structured logs или production runtime packaging.
- **Почему необходимо:** превращает редакторскую сцену в воспроизводимый пользовательский проект.
- **Что есть:** JSON scene, profiles, runtime error strings, attribution/license files.
- **Затрагивает:** project manifest, `src/main.rs`, `app.rs`, asset database, CI/release workflow, docs.
- **Новые модули:** build/export pipeline, structured diagnostics/crash context, compatibility policy.
- **Зависимости:** P1-01, P1-03, P5-01.
- **Сложность / приоритет:** XL / Medium.
- **Готовность:** экспортируемый project открывается на чистой машине; missing assets диагностируются с путём/ID; logs включают version/backend; release archive/license attributions are complete.
- **Тесты:** clean-room export/import; path resolution; missing/corrupt assets; release build smoke.

#### P5-03. Developer documentation и compatibility regression corpus

- **Проблема:** README ориентирован на запуск/демо; architecture audit есть, но нет отдельного поддерживаемого development/API contract corpus.
- **Почему необходимо:** ускоряет внешние contributions и защищает миграции/public API.
- **Что есть:** README, `AUDIT.md`, scene fixtures, unit tests, CI.
- **Затрагивает:** `docs/`, README, rustdoc, CI and fixtures.
- **Новые модули:** architecture decision records только для принятых систем; API examples и asset/scene compatibility fixtures.
- **Зависимости:** P1-03, P5-01.
- **Сложность / приоритет:** M / Medium.
- **Готовность:** documented ownership/render frame flow/import boundaries; known limitations and migration policy current; examples compile.
- **Тесты:** rustdoc tests, JSON fixture validation, docs links/scripts check.

## 12. Сравнение с Unity, Unreal Engine и Godot

Это сравнение уровней и архитектурных направлений, не утверждение о feature-by-feature parity с конкретным выпуском движков.

| Аспект | BoneSmashing сейчас | Что полезно перенять | Что избыточно копировать |
|---|---|---|---|
| Unity | Rust/wgpu renderer/editor prototype; нет ECS/gameplay package/runtime | Чёткий asset identity/database, component lifecycle, reusable prefabs, import pipeline, modular authoring | Полный package ecosystem, сложные generic serialization layers и массовую compatibility поверхность без пользователей |
| Unreal | Нет Actor/Component gameplay, visual scripting, full production toolchain | Разделение authored assets/runtime instances, profiling-first, staged build/cook, robust content pipeline | Большой reflection/Blueprint/Nanite-style rewrite; GPU-driven мегасистема без измеренного workload |
| Godot | Уже есть scene hierarchy + editor, но это не полноценная node/script runtime | Scene-centric workflows, inspectability, small core, approachable integrated editor, open resource format | Полную node class hierarchy и editor feature-set без четко выбранной product audience |

### Реалистичный уровень развития

С текущей архитектурой реалистично достичь сильного нишевого Rust desktop 3D engine/editor: PBR asset viewer, medium-sized interactive scenes, scene authoring, basic character animation, plugin/script extensibility и постепенно — physics/audio. Потенциал поддержан существующей modular Rust codebase; полной переписки не требуется.

Parity с Unity/Unreal/Godot по объёму экосистемы, cross-platform authoring, rendering techniques и production tooling нереалистична без многолетней команды. Преимущество BoneSmashing может быть в малом понятном Rust API, быстрых специализированных editor workflows, воспроизводимых профилях и переносимости assets/projects — если эти направления будут важнее количества графических эффектов.

## 13. NEXT 10 TASKS — рекомендуемая последовательность

1. **P0-01 — Исправить per-instance morph deformation (выполнено).** Исправляет независимое редактирование копий одного меша и предотвращает дальнейшее усложнение некорректного animation path. Открывает корректное копирование/анимацию facial morph assets. Дальше — P1-04 и измерение производительности на сцене с morph assets.
2. **P1-04 — Дополнить benchmark/import telemetry.** Уже есть хороший renderer profiler; расширить его дешевле, чем строить новый. Это важнее случайных «оптимизаций» и даёт доказательства для CPU prep, environment bake и asset budgets. После — P2-01 и решения по IBL bake.
3. **P1-01 — Спроектировать Asset Database + typed stable handles.** Сейчас индексы vectors усложняют shared assets/streaming/editor. Это важнее Content Browser, потому что обеспечивает его корректной identity. После — P1-02, P1-03 и P3-02.
4. **P1-02 — Добавить cancel/progress/staged upload для I/O.** Самое ощутимое reliability улучшение при тяжёлых imports; при этом reuse существующих worker/result APIs. После — P1-03 и asset import UI в Content Browser.
5. **P1-03 — Сделать portable project manifest и atomic scene save.** После stable asset IDs устранить absolute-path переносимость и защитить сохранение. Важнее prefab editor, потому что prefabs тоже зависят от project references. После — P3-04 и P5-02.
6. **P2-01 — Оптимизировать scene preparation по новым baseline.** Сначала измерить, затем убрать доказанные CPU расходы полных traversals/rebuilds, сохраняя shadows/culling. Это предпочтительнее Deferred/GPU-driven, потому что совместимо с текущим pipeline. После — P2-02 и Forward+ при доказанном необходимости.
7. **P2-04 — Добавить GPU capability tiers/fallback material pipeline.** Текущий 18 texture floor — фактический барьер установки. Устранение барьера важнее добавления TAA, которое только увеличит GPU requirements. После — P5-01 и расширение тестовой аппаратной матрицы.
8. **P2-02 — Ввести LOD workflow.** После измерений и устойчивых Asset IDs уменьшать стоимость mesh-heavy дальних объектов, не меняя shading architecture. Это приоритетнее deferred для типичного scene content. После — occlusion culling/GPU-driven только если профили показывают пользу.
9. **P3-02 — Реализовать Content Browser + previews.** Это максимальный редакторский UX прирост после готовности project asset index. Он делает уже существующий importer и asset types удобными, не дублируя их. После — Material Editor и Prefab Editor.
10. **P3-03 — Сериализуемые Material Assets и Material Editor.** Создаёт повторно используемый авторинг поверх уже развитого PBR pipeline. Это важнее Shader Graph: сначала нужен качественный материал/data model, затем graph authoring можно рассматривать. После — prefab overrides, shader graph только если он действительно нужен.

Пункты 1–5 устраняют correctness/ownership/reproducibility риски; 6–8 масштабируют renderer с измерениями; 9–10 превращают внутренние системы в полноценный authoring workflow. Physics, Audio, Scripting и Visual Scripting намеренно не помещены в NEXT 10: это большие независимые направления, которые не решают ближайшие подтверждённые ограничения.

## 14. Рекомендуемая последовательность разработки

1. Исправить morph target ownership и зафиксировать regression test (P0-01 выполнено; GPU visual regression остаётся неподтверждённым).
2. Расширить существующий profiler: build/hardware/scene identity, import stage timings, сырые сравнимые профили. Получить baseline на доступном fixed GPU, не публикуя непроверенные FPS.
3. Принять AssetId/runtime handle contract и общий resource ownership policy; адаптировать текущие MeshId/MaterialId через migration wrapper.
4. После него сделать cooperative jobs/progress/staged uploads и project manifest/atomic scene writes; сохранить совместимость scene v10 migrations.
5. Снять профили на benchmark scene, renderer feature scene, stress scene, synthetic 1k/10k/100k и на animated/morph assets; оптимизировать один bottleneck за change.
6. Ввести минимальные capability tiers; затем LOD и только нужные screen-space/shadow features.
7. Построить Content Browser и Material Assets на stable IDs; затем prefabs и memory-aware undo.
8. Выбрать продуктовый gameplay vertical slice (Physics + Audio + scripting либо renderer/editor-focused workflow) до инвестиций в ECS, plugins, navigation, terrain, particles и visual scripting.
9. Зафиксировать supported platform matrix, clean project export, release builds и long-term compatibility policy.

### Одна задача, с которой рекомендуется начать

**P0-01 выполнено.** Следующей рекомендуемой задачей остаётся P1-04: дополнить benchmark/import telemetry. Сначала нужно получить воспроизводимую baseline-метрику для последующей оптимизации; затем профиль morph assets позволит измерить стоимость shader-пути на целевом GPU.
