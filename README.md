<div align="center">

<img src="docs/media/cover.jpg" alt="RustCord — Native Discord Client with Built-in Proxy" width="100%">

# RustCord (Proxy Edition)

**Лёгкий нативный клиент Discord для Windows на Rust (`egui`) со встроенным SOCKS5 / HTTP-прокси и автообновлениями.**<br>
Без Electron и лишних зависимостей, без DLL-инжекторов (Droute / MinHook) и с поддержкой встроенных модов Rencord.

<a href="https://github.com/Dmitry-Abalin/RustCord/releases/latest"><img src="https://img.shields.io/badge/Download%20for%20Windows-5865F2?style=for-the-badge&logo=windows&logoColor=white" alt="Download RustCord for Windows"></a>

![Release](https://img.shields.io/github/v/release/Dmitry-Abalin/RustCord?style=flat-square&label=release&color=5865F2)
![Downloads](https://img.shields.io/github/downloads/Dmitry-Abalin/RustCord/total?style=flat-square&color=2b2b2b)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-2b2b2b?style=flat-square)
![Built with](https://img.shields.io/badge/Rust%20%2B%20egui-2b2b2b?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-PolyForm--Noncommercial--1.0.0-2b2b2b?style=flat-square)

**[Что нового в форке](#что-добавлено-в-этом-форке) · [Установка](#установка) · [Настройка прокси](#настройка-прокси) · [Автообновления](#автообновления-и-синхронизация-с-апстримом) · [Сборка](#сборка-из-исходников) · [Лицензия](#апстрим-и-лицензия)**

</div>

> [!WARNING]
> RustCord — неофициальный клиент Discord. Использование сторонних клиентов противоречит условиям обслуживания Discord; вы используете его на свой страх и риск.

---

## Что добавлено в этом форке

Этот репозиторий — форк [VRonGitHub/RustCord](https://github.com/VRonGitHub/RustCord) с нативной поддержкой прокси на уровне всего сетевого стека клиента (`crates/rc-proxy`):

- **Нативный TCP и UDP прокси (`SOCKS5h` + `HTTP CONNECT`)**:
  - **TCP** (REST API, авторизация, Gateway WebSocket, загрузка медиа и картинок, встроенный апдейтер и реестр тем/плагинов) работает через `socks5h://` или `http://` с поддержкой логина и пароля.
  - **UDP** (голосовые каналы и демонстрация экрана Go Live) использует собственный безопасный клиент **SOCKS5 `UDP ASSOCIATE`** (`RFC 1928` / `RFC 1929`, `No-Auth` и `Username/Password`).
  - **WebView2** (экран входа, капча и встроенные плееры) автоматически получает активный прокси через `wry::WebViewBuilder::with_proxy_config`.
- **Автопереподключение и устойчивость**:
  - Отслеживание обрыва управляющего TCP-соединения SOCKS5 (`control_closed()`) и смены конфигурации (`proxy_gen`) с автоматическим переподключением Gateway, голоса и стрима.
  - Опциональный **авто-фоллбэк на прямое соединение (`Fallback to direct`)**: если прокси выключен или недоступен, клиент автоматически переходит на прямой маршрут (удобно с Zapret).
- **Удобный UI без перезапуска клиента**:
  - Верхняя панель **Proxy** прямо на экране входа (можно настроить прокси до запуска WebView2) и раздел **Settings → Proxy** внутри клиента.
  - Встроенная кнопка проверки **Test Connection** (**TCP + UDP ASSOCIATE**).
- **Автосинхронизация с апстримом и автосборка релизов**:
  - Встроенный апдейтер проверяет релизы этого форка (`Dmitry-Abalin/RustCord`).
  - Ежедневный GitHub Actions workflow подтягивает новые теги `VRonGitHub/RustCord` и автоматически собирает свежие релизы `<tag>-proxy`.

---

## Установка

Скачайте нужный вариант со страницы [**Releases**](https://github.com/Dmitry-Abalin/RustCord/releases/latest):

1. **Установщик (`RustCordSetup-*.exe`)** — стандартная установка на Windows с проверкой SHA-256 и встроенным автообновлением из этого форка.
2. **Портативная версия (`RustCord-portable.zip`)** — распакуйте `rustcord.exe` в любую папку и запускайте напрямую.

---

## Настройка прокси

Совместим с **v2rayN**, **NekoBox**, **Clash Verge**, **sing-box** и любым SOCKS5 / HTTP прокси:

1. Нажмите **Proxy** в верхней панели на экране входа (или перейдите в **Settings → Proxy**).
2. Включите **Enable Proxy**, выберите **SOCKS5 (TCP + UDP)** (рекомендуется для голоса и Go Live) или **HTTP (TCP only)**.
3. Укажите хост и порт (например, `127.0.0.1` и `20808`), при необходимости логин и пароль.
4. Нажмите **Test Connection** для проверки **TCP** и **UDP ASSOCIATE**.
5. Нажмите **Save & Apply** — настройки сразу сохранятся в `proxy.json` и применятся без перезапуска.

---

## Автообновления и синхронизация с апстримом

- **Синхронизация (`.github/workflows/upstream-sync.yml`)**: каждый день в `06:00 UTC` (или вручную) проверяет новые теги `v*` в `VRonGitHub/RustCord`, мержит их в `main`, обновляет `.upstream-version`, ставит тег `<версия>-proxy` и запускает сборку.
- **Сборка релиза (`.github/workflows/release.yml`)**: собирает `RustCordSetup-<версия>.exe`, `.sha256` и `RustCord-portable.zip` на Windows-раннере GitHub Actions и публикует их в Releases.

---

## Сборка из исходников

```powershell
git clone https://github.com/Dmitry-Abalin/RustCord.git
cd RustCord
cmd /c build-installer.cmd
```

Готовый установщик и контрольная сумма появятся в папке `dist/`.

---

## Апстрим и лицензия

- Оригинальный проект: [**VRonGitHub/RustCord**](https://github.com/VRonGitHub/RustCord)
- Лицензия: **PolyForm-Noncommercial-1.0.0** (см. [LICENSE](LICENSE)).
