# gyrfalcon как служба systemd (Debian 11, x86_64)

Комплект для сервера, где gyrfalcon работает постоянно и отвечает агентам по
HTTP. Ставится из-под root; на целевой машине не нужны ни Rust, ни Docker.

| Файл | Что это | Куда |
|---|---|---|
| `gyrfalcon` | готовый бинарь, Debian 11, x86_64 | `/usr/local/bin/gyrfalcon` |
| `gyrfalcon.service` | файл службы | `/etc/systemd/system/gyrfalcon.service` |
| `gyrfalcon.env` | настройки — аргументы запуска | `/etc/gyrfalcon/gyrfalcon.env` |
| `dictionary-all-configs.db` | словарь векторов смыслового поиска (40 МБ) | `/usr/share/gyrfalcon/dictionary.db` |
| `Dockerfile` | рецепт пересборки бинаря; для установки не нужен и в архив комплекта не входит — лежит в репозитории | остаётся в репозитории |

На сервер файлы едут одним архивом `gyrfalcon-0.1.27-debian11-systemd.tar.gz`
всё из этой таблицы, кроме `Dockerfile`. В репозитории архива нет: он
собирается из папки комплекта командой из раздела «Архив комплекта» в конце.
На сервере:

```bash
tar -xzf gyrfalcon-0.1.27-debian11-systemd.tar.gz
cd gyrfalcon-0.1.27-debian11-systemd
```

Команды ниже — из этого каталога.

Сервер отвечает на `http://127.0.0.1:9000/mcp`, только с этой машины.
Аутентификации и TLS у него нет — с других машин к нему идут туннелем
(«Подключение с другой машины»).

## Установка

```bash
sudo useradd --system --home-dir /var/lib/gyrfalcon --shell /usr/sbin/nologin gyrfalcon
sudo install -m 0755 gyrfalcon /usr/local/bin/gyrfalcon
sudo install -d -m 0755 -o gyrfalcon -g gyrfalcon /var/lib/gyrfalcon/index
sudo install -d -m 0755 /etc/gyrfalcon
sudo install -m 0644 gyrfalcon.service /etc/systemd/system/gyrfalcon.service
sudo install -m 0644 gyrfalcon.env /etc/gyrfalcon/gyrfalcon.env
sudo install -D -m 0644 dictionary-all-configs.db /usr/share/gyrfalcon/dictionary.db
sudo systemctl daemon-reload
sudo systemctl enable --now gyrfalcon.service
```

Служба поднята, если отвечает проверка:

```bash
curl -s -X POST http://127.0.0.1:9000/mcp \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":0,"method":"ping"}'
# {"id":0,"jsonrpc":"2.0","result":{}}
```

Отвечать пока нечему: в `/var/lib/gyrfalcon/index` нет ни одного индекса.
Следующий шаг — положить туда индекс.

## Индекс

Каждый `*.db` в каталоге индексов — отдельный проект; имя проекта — имя
файла без расширения. Положенный позже индекс подхватывается без
перезапуска службы. Индекс должен быть читаем для пользователя `gyrfalcon`.

**Собрать на сервере.** Нужна выгрузка конфигурации 1С: каталог с
`Configuration.xml` (обычно `<выгрузка>/src`), читаемый для `gyrfalcon`:

```bash
sudo runuser -u gyrfalcon -- \
  gyrfalcon build /путь/к/выгрузке/src --out /var/lib/gyrfalcon/index/erp.db \
    --dict /usr/share/gyrfalcon/dictionary.db
```

`--dict` — словарь векторов, и пропускать его не стоит. Со словарём поиск по
смыслу (`find`) различает, что к чему: на пробной выгрузке запрос «реквизит»
без словаря находил нужный метод с оценкой 0,70 и прихватывал посторонний со
словом «смысл», со словарём — 0,83 и без постороннего. Без словаря индекс
собирается, работает и молча отвечает хуже; заметить это можно только по
качеству ответов.

Словарь копируется **внутрь** индекса, поэтому индекс со словарём весит
примерно на 40 МБ больше и самодостаточен: куда бы его ни перенесли, смысловой
поиск при нём.

**Принести готовым.** Индекс, собранный на другой машине, кладут туда же от
root, открывать его на запись службе не нужно:

```bash
sudo install -m 0644 erp.db /var/lib/gyrfalcon/index/erp.db
```

У такого индекса записан путь к исходникам той машины. Здесь он недоступен, и
свою свежесть индекс проверить не сможет: сервер предупреждает
«свежесть индекса не проверена». Для работы это не мешает.

**Пересобрать.** Тот же `build` с теми же `--out` и `--dict`; останавливать
службу не нужно — на время сборки проект отвечает «идёт полная пересборка».

**Что читает словарь ещё.** Словарь нужен каждой полной пересборке, а
полные пересборки делают и без человека: `--git-sync` — после правки
метаданных (`.xml`) в репозитории, агент — инструментом `rebuild_index`
(при `--allow-rebuild`). Второй берёт словарь из самого индекса, первый — из
файла по `--dict` в настройках службы. Поэтому файл словаря в
`/usr/share/gyrfalcon` и флаг `--dict` уже входят в настройки комплекта: не
удаляйте файл и не выкидывайте флаг.

## Подключение агентов

На машине, где работает агент (не на сервере):

```bash
claude mcp add --transport http gyrfalcon http://127.0.0.1:9000/mcp
```

или в `.mcp.json` проекта:

```json
{
  "mcpServers": {
    "gyrfalcon": { "type": "http", "url": "http://127.0.0.1:9000/mcp" }
  }
}
```

для Codex — в `~/.codex/config.toml`:

```toml
[mcp_servers.gyrfalcon]
url = "http://127.0.0.1:9000/mcp"
```

Роли под один сервер ставит `gyrfalcon install --server-url http://127.0.0.1:9000/mcp`
(бинарь для Windows — в релизах проекта).

### С другой машины

Аутентификации и TLS у сервера нет, поэтому петля — умолчание, а наружу его
выводят не портом, а туннелем. На машине агента:

```bash
ssh -N -L 9000:127.0.0.1:9000 пользователь@сервер
```

и агент подключается к тому же `http://127.0.0.1:9000/mcp`.

Открыть порт в сеть всё же можно — `--bind 0.0.0.0` в настройках. Тогда
всё, что перед портом (файрвол, VPN), — ваша забота: сервер предупреждает об
этом при старте. Запросы с заголовком `Origin` чужого сайта он отклоняет
(403), но это защита от браузерной страницы, а не аутентификация.

## Настройка

Настройки — аргументы команды `gyrfalcon serve` в `/etc/gyrfalcon/gyrfalcon.env`,
в переменной `GYRFALCON_ARGS`; файл с комментариями ко всем флагам —
`gyrfalcon.env` в комплекте. После правки:

```bash
sudo systemctl restart gyrfalcon.service
```

Файл читает systemd, а не оболочка: значение с пробелами берут в кавычки
(`--index-dir "/путь с пробелами"`), переменные друг через друга не
подставляются. `daemon-reload` нужен только после правки самого файла
службы или файлов-надстроек к нему.

Частое:

| Что | Как |
|---|---|
| Порт | `--port 9100` (в комплекте — 9000) |
| Другой каталог индексов | `--index-dir /путь` |
| Набор инструментов агентам | `--profile all\|analysis\|scout` |
| Одновременных запросов | `--workers 4` |
| Словарь векторов для полных пересборок | `--dict /usr/share/gyrfalcon/dictionary.db` (уже в настройках) |
| Разрешить агенту `rebuild_index` | `--allow-rebuild` |
| Догонять правки `.bsl` самому | `--auto-update` |
| Тянуть выгрузку из git | `--git-sync 15m` |
| Память под векторы смыслового поиска | `--semantic-cache-mb 1536` (потолок; на больших конфигурациях служба дорастает до него) |

### Что просит права

Служба работает от `gyrfalcon` без каких-либо прав и может писать только в
`/var/lib/gyrfalcon`. Чего-то ещё просят три флага.

| Флаг | Что нужно |
|---|---|
| `--auto-update` | запись в каталог индексов. Индексы в `/var/lib/gyrfalcon` уже открыты; каталог в другом месте — сделать `gyrfalcon` его хозяином |
| `--allow-rebuild` | то же: пересборка пишет `<индекс>.new` и журнал рядом с индексом. Только с `--profile all` |
| `--dict` | чтение файла словаря службой. `/usr/share/gyrfalcon/dictionary.db` после установки читается всеми |

| `--git-sync` | `git` на сервере; рабочая копия выгрузки, доступная `gyrfalcon` на запись; доступ к удалённому репозиторию от его имени (`HOME` службы — `/var/lib/gyrfalcon`) |

Каталог вне `/var/lib/gyrfalcon` открывают надстройкой — файлом в
`/etc/systemd/system/gyrfalcon.service.d/`, например `source.conf`:

```ini
[Service]
ReadWritePaths=/srv/erp
```

Затем `sudo systemctl daemon-reload && sudo systemctl restart gyrfalcon.service`.
Через `sudo systemctl edit gyrfalcon.service` reload делается сам.
Править сам `gyrfalcon.service` не стоит: обновление комплекта его заменит.

Без нужных прав служба не молчит: причина видна в `list_projects` — например,
`last_result: "ОШИБКА pull: … Read-only file system"`.

## Эксплуатация

```bash
systemctl status gyrfalcon.service       # состояние
journalctl -u gyrfalcon.service -f       # журнал сервера, под живым хвостом
journalctl -u gyrfalcon.service -n 50    # последние строки
systemctl restart gyrfalcon.service      # после правки настроек
```

**Обновление бинаря.** Файл заменяют прямо на работающей службе, затем
перезапуском подхватывается новая версия:

```bash
sudo install -m 0755 gyrfalcon /usr/local/bin/gyrfalcon
sudo systemctl restart gyrfalcon.service
```

**Снятие.**

```bash
sudo systemctl disable --now gyrfalcon.service
sudo rm /etc/systemd/system/gyrfalcon.service
sudo rm -r /etc/gyrfalcon /usr/share/gyrfalcon
sudo systemctl daemon-reload
# индексы и пользователь — по желанию:
sudo rm -r /var/lib/gyrfalcon && sudo userdel gyrfalcon
```

## Если не работает

| Признак | Причина и что делать |
|---|---|
| `status=203/EXEC`, «Exec format error» | бинарь не для этой системы: он собран под x86_64. `uname -m` на сервере обязан показать `x86_64` |
| `Start request repeated too quickly`, состояние `failed` | пять запусков за минуту окончились отказом. Причина — в `journalctl -u gyrfalcon.service -n 30` (занятый порт, неверный флаг, недоступный каталог). Устранив: `sudo systemctl reset-failed gyrfalcon.service && sudo systemctl start gyrfalcon.service` |
| «Failed to load environment files» | нет `/etc/gyrfalcon/gyrfalcon.env` — положить из комплекта |
| «неизвестный параметр» в журнале | опечатка в `GYRFALCON_ARGS`. Строка со скобками (`${GYRFALCON_ARGS}`) в файле службы тоже так не работает — только `$GYRFALCON_ARGS` |
| агент получает «индекс … недоступен» | индекса нет по пути из `--index-dir` либо он не читаем для `gyrfalcon`: `sudo runuser -u gyrfalcon -- ls -l /var/lib/gyrfalcon/index` |
| `status=226/NAMESPACE`, в журнале «Failed to set up mount namespacing» | в надстройке `ReadWritePaths=` назван каталог, которого нет. Исправить путь или создать каталог, затем `daemon-reload` |
| `build`: «словарь не найден: …» | неверный путь в `--dict`. Сборка отказывает целиком: индекс без словаря не остаётся незамеченным |
| в `list_projects` `last_result`: «ОШИБКА пересборки после pull: … словарь не найден» | файла нет по пути из `--dict` — вернуть его на место. Живой индекс цел: неудачная пересборка его не трогает |
| `find` не находит по смыслу то, что в конфигурации точно есть | индекс мог быть собран без словаря. Пересобрать с `--dict`: сборка без него не отказывает, а просто оставляет смысловой поиск слабее |
| в `list_projects` `last_result` с «Read-only file system» | флагу не хватает записи вне `/var/lib/gyrfalcon` — надстройка `ReadWritePaths=` («Что просит права») |
| `last_result`: «ПРОПУЩЕНО: исходники не в git» | выгрузка проекта не в git-репозитории — `--git-sync` для неё не действует |
| `status=31/SYS` сразу после старта | фильтр системных вызовов не пропускает что-то нужное этой сборке. Закомментировать строку `SystemCallFilter=@system-service` в файле службы, `daemon-reload`, перезапустить |
| по HTTP `403` | у запроса заголовок `Origin` не своей машины — сервер так отвечает браузерным страницам |
| по HTTP `404` | адрес без `/mcp` |

## Пересборка бинаря

Нужна при правке исходников или другой цели (другая архитектура, свежий
компилятор). На машине сборки нужен Docker; на сервер — по-прежнему ничего.

```bash
cd <корень репозитория>
docker build -f deploy/linux/systemd/Dockerfile -t gyrfalcon-debian11 .
docker create --name gyrfalcon-debian11 gyrfalcon-debian11 true
docker cp gyrfalcon-debian11:/usr/local/bin/gyrfalcon deploy/linux/systemd/gyrfalcon
docker rm gyrfalcon-debian11
```

Сборка идёт в самом Debian 11 его компилятором: бинарь связывается с glibc
2.31 и не требует от сервера ничего новее. На машине с Apple Silicon она
идёт под эмуляцией (там, где собирался этот бинарь, — около трёх минут).

Другая версия компилятора — аргументом `--build-arg RUST=1.101.0`.

## Архив комплекта

Собирается из папки комплекта — `deploy/linux/systemd` репозитория. Флаги
`--no-…` и `COPYFILE_DISABLE` нужны только на macOS: без них в архив
попадают её служебные атрибуты, и GNU tar на сервере печатает по
предупреждению на каждый файл. Владелец `root` — чтобы файлы,
распакованные через `sudo`, не остались за чужим номером пользователя.

```bash
cd deploy/linux/systemd
N=gyrfalcon-0.1.27-debian11-systemd
T=$(mktemp -d) && mkdir "$T/$N"
cp gyrfalcon gyrfalcon.service gyrfalcon.env dictionary-all-configs.db README.md "$T/$N/"
COPYFILE_DISABLE=1 tar --no-xattrs --no-mac-metadata --no-acls --no-fflags \
  --uid 0 --gid 0 --uname root --gname root -czf "$N.tar.gz" -C "$T" "$N"
rm -r "$T"
# архив: deploy/linux/systemd/gyrfalcon-0.1.27-debian11-systemd.tar.gz
```

На Linux те же флаги владельца записываются `--owner=0 --group=0`, а
`--no-…` и `COPYFILE_DISABLE` не нужны. Имя `N` меняется вместе с версией в
имени архива и в команде распаковки выше.

## О бинаре из комплекта

| | |
|---|---|
| Версия | gyrfalcon 0.1.27 |
| Исходники | ветка `feat/windows-service`, коммит `3d395fe` |
| Компилятор | Rust 1.100.1 (тот, которым проект проверяет CI), release, LTO, без отладочной информации |
| Платформа | Linux x86_64 (ELF, PIE), glibc не старше 2.30 |
| Внешние библиотеки | только `libc.so.6` и `libgcc_s.so.1` — обе есть в базовом Debian 11 |
| Размер | 10 МБ |

Что из этого проверено вживую, а что нет — в конце файла, «Чем подтверждено».

## Чем подтверждено

Стенд: образ Debian 11 с настоящим systemd 247.3 (столько же ставит
Debian 11) в контейнере на машине с Apple Silicon, то есть x86-64 под
эмуляцией. На нём по командам из этого файла прошло:

- установка, включение, проверка `ping`;
- сборка индекса от пользователя службы и ответ по нему после старта
  службы — без перезапуска;
- индекс, положенный от root в `/opt` с правами только на чтение;
- путь с пробелами в настройках;
- возврат после `SIGKILL`, честный отказ после пяти неудачных запусков и
  внятный отказ без файла настроек;
- `--git-sync`: служба затянула правку из репозитория, индекс обновился,
  новая функция нашлась; без надстройки `ReadWritePaths=` — назвала причину;
- `--bind 0.0.0.0`: предупреждение при старте, ответ по сетевому адресу,
  `403` на чужой `Origin`;
- замена бинаря на работающей службе, снятие по инструкции;
- словарь: установка, сборка индекса с ним (28 880 векторов внутри индекса)
  и без него, отказ при неверном пути, полная пересборка через `--git-sync`
  со словарём и отказ без него (индекс остаётся целым), `rebuild_index`
  агентом под службой — словарь «из индекса», пересборка прошла;
- отказ `226/NAMESPACE`, когда каталог из `ReadWritePaths=` не существует.

Фильтр системных вызовов (`SystemCallFilter=@system-service`) проверен
отдельно: на стенде systemd его наложить не может, поэтому тот же список
вызовов наложил Docker, и под ним прошли сборка индекса, работа с
`--auto-update` (в том числе догон индекса после правки модуля), `find`,
`grep`, `sql` и git-операции синхронизации.

Не проверено: настоящий сервер с Debian 11 на железе (в том числе запуск
службы при загрузке — проверена только сама включённость), `--semantic-cache-mb`
под службой и поиск по смыслу на настоящей выгрузке: словарь проверен на
пробной выгрузке из одного модуля, где виден только сам факт сигнала.
