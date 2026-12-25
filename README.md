# TikTokMaster

Minimalist local Windows video mastering studio written in **Rust** (`tao` + `wry` / WebView2) with a companion CLI and automated 5-point QA verification.

Designed for preparing edits and anime clips for TikTok with clean encoding, accurate color, and fast playback compatibility — **100% local, no cloud uploads, no subscriptions, no broken containers.**

---

## Возможности / Features

- **Native Rust Desktop App (`TikTokMaster.exe`)** — ~1.5 MB standalone binary with embedded minimalist warm-monochrome UI, smooth GPU animations, native drag-and-drop from Explorer, and zero flashing console windows.
- **3 понятных режима вместо сложных кодеков (v2.1 Autopilot):**
  - **`Автопилот`** *(по умолчанию)* — ничего настраивать не нужно: программа сама анализирует исходник, выбирает оптимальный путь (копирование без потерь, `libx264 slow` или `NVENC` для длинных роликов), запускает обработку сразу после добавления и понятным языком объясняет, что делает с каждым файлом.
  - **`Аниме и эдиты`** — максимум чёткости линий (`libx264 slow CRF 14`), Deband для тёмных сцен, мягкий CAS (`0.20`) и 2-проходная нормализация громкости (`-14 LUFS`).
  - **`Очень быстро`** — аппаратный `h264_nvenc` (`preset p7`, `tune hq`, `multipass fullres`, `spatial-aq`, `temporal-aq`, `b_ref_mode middle`) с автоматическим fallback на `libx264`.
- **Автозапуск при перетаскивании** — кидаете файл в окно, и обработка стартует сама (переключатель под режимами).
- **Раздел `Для профи`** — все тонкие параметры (движок `auto_smart` / `x264_master` / `nvenc_rtx` / `copy_only`, CRF, битрейт, пресет, CAS, Deband, Loudnorm) скрыты в раскрывающемся меню с бейджем `Свои` и кнопкой `Вернуть Автопилот`.
- **Цвет и полировка:**
  - Даунскейл **Lanczos без апскейла** до 1080p.
  - Автоматический тонмаппинг **HDR10/HLG → SDR BT.709** (`zscale` + `tonemap=hable`).
  - Явные теги цвета `BT.709 TV-range`.
  - Опциональные **Deband**, **CAS-резкость**, **2-проходной Loudnorm (`-14 LUFS`, `-1.0 dBTP`)**, AAC-LC `48 kHz` stereo (`twoloop`), `+faststart`.
- **Автоматическая 5-ступенчатая QA-проверка:**
  1. Структура контейнера (`+faststart`, `moov` перед `mdat`).
  2. Совместимость с TikTok (`H.264`, `yuv420p`, `≤1080p`, `BT.709`, `AAC 48 kHz`).
  3. **SHA-256** проверка видеопотока (`100% бит-в-бит` при копировании).
  4. **SHA-256** / проверка аудиопотока.
  5. Полное тестовое декодирование видео и звука через `ffmpeg` (`0 ошибок`).

## Требования

- Windows 10/11 с **WebView2 Runtime** (предустановлен в Windows 11).
- `ffmpeg` и `ffprobe` в `PATH`.

## Использование

### GUI
Запустите `TikTokMaster.exe` или перетащите видеофайлы прямо на окно / ярлык программы.

Горячие клавиши:
- `Ctrl+O` — выбрать файлы
- `Enter` — запустить обработку очереди
- `Esc` — закрыть панель настроек

### CLI
```powershell
tiktok-master-cli.exe input.mp4
tiktok-master-cli.exe --profile anime_max input.mov
tiktok-master-cli.exe --engine x264_master --crf 15 --deband --cas 0.25 --loudnorm input.mov
tiktok-master-cli.exe --engine nvenc_rtx --max-mbps 20 --out-dir .\out clip1.mp4 clip2.mp4
tiktok-master-cli.exe --verify-only output.mp4
```

Также поддерживается пакетное перетаскивание файлов на `QuickOptimize_DropHere.bat`.

## Сборка из исходников

```powershell
cargo test -- --nocapture
cargo build --release
```

Бинарники появятся в `target\release\tiktok_master.exe` и `target\release\tiktok-master-cli.exe`.

## Лицензия

[MIT](LICENSE)
