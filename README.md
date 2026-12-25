<div align="center">
  <a href="https://github.com/Simpix/tiktok-master/releases/latest">
    <img src="docs/media/hero-banner.png" alt="TikTokMaster v2.1.0 — локальная студия подготовки видео для TikTok" width="100%" />
  </a>

  <br />

  <p>
    <a href="https://github.com/Simpix/tiktok-master/releases/latest"><img src="https://img.shields.io/github/v/release/Simpix/tiktok-master?label=release&color=141413&style=flat-square" alt="Latest release" /></a>
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-787774?style=flat-square" alt="Windows 10/11" />
    <img src="https://img.shields.io/badge/Rust-WebView2-141413?style=flat-square" alt="Built with Rust and WebView2" />
    <img src="https://img.shields.io/badge/binary-1.6%20MB-2D5D31?style=flat-square" alt="Binary size 1.6 MB" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-787774?style=flat-square" alt="MIT License" /></a>
  </p>

  <p>
    <strong>Минималистичная локальная студия мастеринга видео для TikTok на Rust.</strong><br />
    Просто перетащите ролик — программа сама выберет оптимальный путь, сохранит максимум резкости и цвета, и проверит результат 5 автоматическими тестами.
  </p>

  <p>
    <a href="https://github.com/Simpix/tiktok-master/releases/latest"><strong>Скачать TikTokMaster v2.1.0 (.exe)</strong></a>
    &nbsp;·&nbsp;
    <a href="#до-и-после-качество-картинки">До и после</a>
    &nbsp;·&nbsp;
    <a href="#автопилот-в-действии">Демо</a>
    &nbsp;·&nbsp;
    <a href="#быстрый-старт">Быстрый старт</a>
    &nbsp;·&nbsp;
    <a href="#cli">CLI</a>
  </p>
</div>

---

## До и после: качество картинки

Слева — типичная пережатая загрузка с пикселизацией, мылом и тусклыми цветами. Справа — чистый результат **TikTokMaster** (`1080p`, явный `BT.709`, чёткие линии без ступенек в тёмных сценах).

<p align="center">
  <img src="docs/media/compare-quality.png" alt="Сравнение качества аниме: слева пиксели, мыло и тусклый цвет при обычной загрузке, справа чёткое изображение TikTokMaster" width="100%" />
</p>

---

## Автопилот в действии

Перетащили файл в окно — обработка стартует сама, карточка простым языком объясняет каждое действие, а после завершения раскрывается полный 5-ступенчатый отчёт проверки качества.

<p align="center">
  <img src="docs/media/demo-autopilot.gif" alt="Перетаскивание 4K HDR видео, автозапуск, прогресс и раскрытие 5-ступенчатого отчёта QA" width="100%" />
</p>

---

## 3 понятных режима + раздел «Для профи»

Никаких непонятных флагов на главном экране — три человеческих режима с плавным переключателем. Все тонкие настройки (`CRF`, битрейт, `CAS`, `Deband`, `Loudnorm`, выбор движка) аккуратно убраны в раскрывающуюся панель **«Для профи»**.

<p align="center">
  <img src="docs/media/demo-modes.gif" alt="Переключение режимов Автопилот, Аниме и эдиты, Очень быстро и открытие панели Для профи" width="100%" />
</p>

| Режим | Когда выбирать | Что делает под капотом |
| :--- | :--- | :--- |
| **Автопилот** *(по умолчанию)* | Всегда — ничего настраивать не нужно | Сам определяет лучший путь: `Stream Copy` (0% потерь) для чистых файлов, `libx264 slow` для коротких роликов, `RTX NVENC` для роликов длиннее 90 с |
| **Аниме и эдиты** | Максимальная чёткость линий и тёмных сцен | `libx264 slow CRF 14`, `Deband`, мягкий `CAS 0.20`, явный `BT.709` и 2-проходная нормализация `-14 LUFS` |
| **Очень быстро** | Когда нужно выложить ролик прямо сейчас | Аппаратный `h264_nvenc p7 HQ` (`multipass fullres`, `spatial/temporal AQ`, `b_ref_mode middle`) с авто-fallback на `libx264` |
| **Для профи** | Полный ручной контроль | Выбор движка (`auto_smart`, `x264_master`, `nvenc_rtx`, `copy_only`), ручной `CRF`, потолок битрейта, FPS, фильтры и папка вывода с бейджем **«Свои»** и кнопкой **«Вернуть Автопилот»** |

---

## Интерфейс

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/media/screen-autopilot.png" alt="Главный экран TikTokMaster в режиме Автопилот" width="100%" /><br />
      <sub><strong>Чистый старт:</strong> перетащил видео — и всё работает само</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/media/screen-queue-qa.png" alt="Очередь задач с раскрытым отчётом 5 проверок QA" width="100%" /><br />
      <sub><strong>Понятный результат:</strong> человеческое описание и 5/5 QA</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/media/screen-pro-drawer.png" alt="Раскрывающаяся панель Для профи с ручными параметрами" width="88%" /><br />
  <sub><strong>Панель «Для профи»:</strong> все тонкие параметры под рукой, но не мешают на главном экране</sub>
</p>

---

## Конвейер мастеринга и 5-ступенчатая QA-проверка

Никаких «сломанных» контейнеров и серых трюков — только честный, эталонный мастеринг: **100% локально, без облаков, без подписок и без потери качества.**

<p align="center">
  <img src="docs/media/pipeline-diagram.png" alt="Схема конвейера TikTokMaster: Анализ, Автопилот, Мастеринг и 5-Point QA" width="100%" />
</p>

После обработки каждый файл автоматически проходит **5 проверок качества**:

| # | Проверка | Что гарантирует |
| :-: | :--- | :--- |
| 1 | **Контейнер (`+faststart`)** | Атом `moov` стоит перед `mdat` — мгновенный старт воспроизведения и быстрая обработка на сервере |
| 2 | **Совместимость с TikTok** | `H.264 High@L4.2`, `yuv420p`, `≤1080p`, явные теги `BT.709 TV-range`, `AAC-LC 48 kHz stereo` |
| 3 | **Целостность видео (SHA-256)** | При копировании подтверждает `100% бит-в-бит` совпадение видеопотока с исходником |
| 4 | **Аудиодорожка (AAC-LC)** | Проверяет `SHA-256` при копировании или чистый энкодинг `48 kHz · stereo · twoloop` |
| 5 | **Полное декодирование** | Прогон всего файла через `ffmpeg -f null -` — **0 ошибок** и **0 предупреждений** |

---

## Быстрый старт

1. Скачайте **`TikTokMaster.exe`** (и при желании `tiktok-master-cli.exe`) из раздела [**Releases**](https://github.com/Simpix/tiktok-master/releases/latest).
2. Убедитесь, что в системе установлены **`ffmpeg` и `ffprobe`** в `PATH`:
   ```powershell
   winget install Gyan.FFmpeg
   ```
3. Запустите **`TikTokMaster.exe`** (Windows 10/11, WebView2 предустановлен в Windows 11) и перетащите видео прямо в окно.

**Горячие клавиши GUI:** `Ctrl+O` — выбрать файлы · `Enter` — запустить очередь · `Esc` — закрыть панель настроек.  
Также можно перетаскивать сразу несколько файлов на **`QuickOptimize_DropHere.bat`**.

### CLI

```powershell
# Автопилот (как в GUI)
tiktok-master-cli.exe input.mp4

# Пресет для аниме и эдитов
tiktok-master-cli.exe --profile anime_max input.mov

# Ручные параметры для профи
tiktok-master-cli.exe --engine x264_master --crf 15 --deband --cas 0.25 --loudnorm input.mov
tiktok-master-cli.exe --engine nvenc_rtx --max-mbps 20 --out-dir .\out clip1.mp4 clip2.mp4

# Только 5-ступенчатая проверка готового файла
tiktok-master-cli.exe --verify-only output.mp4
```

---

## Как сохранить максимум качества при загрузке в TikTok

- Переносите готовый файл на телефон **без мессенджеров** (кабель, облако файлом или AirDrop) — Telegram/WhatsApp пережимают видео.
- Загружайте через **TikTok Studio** (на ПК или с телефона) с включённой опцией загрузки в высоком качестве.
- Не применяйте встроенную обрезку, фильтры и текст поверх кадра в редакторе TikTok — они запускают лишний цикл перекодирования.

---

## Сборка из исходников

```powershell
cargo test -- --nocapture
cargo build --release
```

Готовые бинарники появятся в `target\release\tiktok_master.exe` (~1.6 MB) и `target\release\tiktok-master-cli.exe` (~0.65 MB).

## Лицензия

Распространяется под лицензией [MIT](LICENSE).
