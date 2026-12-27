# Android: release-подпись и публикация

Release-сборка Android подписывается отдельным ключом NEUN Mail. Debug-ключ и
автоматическая debug-подпись для релиза не используются: без настроенной
подписи release-сборка завершается ошибкой.

## Где лежит ключ

- Keystore: `releases/android-signing/neun-mail-release.p12` (PKCS#12).
- Параметры: `src-tauri/gen/android/keystore.properties`.
- Alias: `neun-mail-release`; тип ключа RSA 4096, сертификат
  `CN=NEUN Mail, O=NEUN, C=RU`.
- Оба файла исключены из git (`.gitignore`/`gen/android/.gitignore`) и не
  входят в релизные assets. Не добавляйте их в репозиторий, архивы, письма,
  логи или заметки и не печатайте пароль.

`keystore.properties` содержит:

```properties
keyAlias=neun-mail-release
password=<пароль хранилища и ключа>
storeFile=<абсолютный путь к .p12>
```

В `build.gradle.kts` значения `password` используются и как store password,
и как key password. Если перенести проект в другое место, поле `storeFile`
тоже нужно обновить.

## Обязательная резервная копия

**Сохраните `.p12` и пароль от него вместе, минимум в двух надёжных местах.**
Без этой пары нельзя выпустить обновление с тем же `applicationId`
`ru.neun.mail`: APK с чужим или новым ключом Android не установит поверх
существующего приложения. Пароль нельзя восстановить из `.p12`; потеря ключа
означает потерю возможности обновлять установленный NEUN Mail.

Резервная копия должна быть зашифрована и храниться вне рабочего дерева.
Не кладите её в git, GitHub Release, облачную папку с общим доступом или
обычный текстовый файл. Если ключ мог быть раскрыт, не используйте его для
новых релизов без оценки последствий: заменить подпись уже установленного
`ru.neun.mail` на другой ключ нельзя.

## Сертификат

Отпечаток сертификата release-ключа (SHA-256):

```text
AE:94:E4:B0:21:E8:A3:BE:66:41:21:94:34:FB:F4:05:F5:9B:57:FC:88:79:2E:96:DE:2C:2F:CC:FB:40:E0:A6
```

Срок действия: 26.12.2026 16:52:57 +05:00 — 13.05.2054 16:52:57 +05:00.
Это отпечаток сертификата, а не хэш файла APK. Его нужно сверять с выводом
`apksigner verify --print-certs`, а не только с контрольной суммой.

## Пересборка release APK

Из корня репозитория (PowerShell):

```powershell
$env:NO_COLOR='true'
cargo tauri android build --apk --ci
```

Команда собирает release-сборку WASM/интерфейса и Rust, затем подписывает
release APK. Результат:

`src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk`

Это универсальный APK для поддерживаемых ABI. Debug-сборка
(`cargo tauri android build --debug --apk`) подписывается иначе и не подходит
для публикации. Без `keystore.properties` Gradle намеренно выбрасывает
ошибку для любой задачи release; не ослабляйте эту проверку и не добавляйте
fallback на debug-подпись.

Длинную сборку лучше перенаправлять в файл, иначе Gradle-демон может держать
stdout пайпа:

```powershell
cmd.exe /c "cargo tauri android build --apk --ci > target\android-release-build.log 2>&1"
```

## Проверка перед загрузкой

`apksigner` и `aapt2` лежат в `%ANDROID_HOME%\build-tools\<версия>\`.

```powershell
& "$env:ANDROID_HOME\build-tools\<версия>\apksigner.bat" verify --verbose --print-certs `
  "src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk"

& "$env:ANDROID_HOME\build-tools\<версия>\aapt2.exe" dump badging `
  "src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk"

Get-FileHash "src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk" -Algorithm SHA256
```

Проверьте:

- `apksigner` — `Verified using v2 scheme ...: true`; v1/v3/v4 для этого APK
  не используются (`false`), один signer и SHA-256 cert = отпечатку выше;
- package `ru.neun.mail`, versionName `0.1.0`, versionCode `1000`;
- `application-debuggable` отсутствует в badging, а в `aapt2 dump xmltree`
  нет атрибута `debuggable` (отсутствие означает false);
- присутствуют ожидаемые ABI (смотрите `lib/<abi>/libneun_mail_lib.so` в
  `aapt2 dump badging`/`unzip -l`), а размер и SHA-256 записаны в
  `docs/STATUS.md` и `docs/releases/v0.1.0.md`;
- `zipalign -c -v 4 <apk>` — `Verification successful`.

Сертификат самого keystore сверяется без печати пароля:

```powershell
$out = & keytool -list -v -keystore "releases\android-signing\neun-mail-release.p12" `
  -storetype PKCS12 -alias neun-mail-release -storepass:env KS_PASS
$out | Select-String 'Alias name|Owner:|Valid from|SHA256:'
```

где `KS_PASS` берётся из `keystore.properties` в памяти (не сохраняйте его в
истории команд или файлах). У release-ключа должен быть `PrivateKeyEntry`.

## Публикация и обновления

- В GitHub Release кладутся только подписанный APK и отдельный файл
  контрольных сумм; keystore и `keystore.properties` туда не попадают.
- Для v0.1.0 Android-файл добавлен в уже существующий релиз без замены
  Windows-ассетов и без переноса тега. Имя файла отражает универсальную
  сборку, а не один ABI.
- После загрузки APK скачивается обратно через GitHub API: размер и SHA-256
  должны совпасть с локальными, ассеты Windows — остаться прежними.
- `versionCode`/`versionName` задаются в
  `src-tauri/gen/android/app/tauri.properties` (сейчас `1001`/`0.1.1`).
  Каждый следующий публичный APK должен иметь больший `versionCode`; подпись
  — тем же release-ключом. Автообновления в приложении нет: APK устанавливается
  вручную, а Android проверит, что подпись совпадает с установленной.
