# Бинарь gyrfalcon под Debian 11 (x86_64) — для комплекта systemd в этом
# каталоге.
#
# Зачем собирать в контейнере. Бинарь связывается с glibc системы, где он
# собран, а новая glibc добавляет символы, которых на старой нет: собранный на
# Debian 12 или в `rust:latest` файл на Debian 11 падает с
# «version `GLIBC_2.3x' not found». Поэтому сборка идёт в самом Debian 11,
# его же компилятором, — итог работает и на новых выпусках.
#
# Платформа задана в FROM, а не флагом: на машине с Apple Silicon сборка тоже
# выходит под x86_64 (через эмуляцию — медленно, но результат тот же).
#
# Как собрать (из корня репозитория — там контекст и .dockerignore):
#
#   docker build -f deploy/linux/systemd/Dockerfile -t gyrfalcon-debian11 .
#   docker create --name gyrfalcon-debian11 gyrfalcon-debian11 true
#   docker cp gyrfalcon-debian11:/usr/local/bin/gyrfalcon deploy/linux/systemd/gyrfalcon
#   docker rm gyrfalcon-debian11
#
# На целевой машине Docker не нужен: ей нужен только файл gyrfalcon.

ARG RUST=1.100.1

FROM --platform=linux/amd64 debian:11@sha256:6f519a81440354a85eb592c5f32109ab80605f6b892455983a6f618bf87fabe9 AS build
ARG RUST

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

# Пакеты — из архива Debian, а не с deb.debian.org: выпуск 11 уже не
# поддерживается (LTS закончился в августе 2026), и часть пакетов оттуда
# удалена — установка падает на 404. Release-файлы архива просрочены по
# Valid-Until, поэтому проверку срока приходится снять: другой способ
# поставить компилятор на неподдерживаемый выпуск — поставить его вручную.
# gcc и libc6-dev — SQLite из исходников (feature `bundled`) и грамматики
# BSL/SDBL (свой build.rs); make — части build-скриптов зависимостей.
# Тег базового образа закреплён по digest: `debian:11` со временем указывает
# на другой образ.
RUN printf '%s\n' \
      'deb http://archive.debian.org/debian bullseye main' \
      'deb http://archive.debian.org/debian-security bullseye-security main' \
      > /etc/apt/sources.list \
 && apt-get -o Acquire::Check-Valid-Until=false update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl gcc libc6-dev make \
 && rm -rf /var/lib/apt/lists/*

# Версия Rust закреплена, а не `stable`: бинарь должен выходить из того
# компилятора, которым проект проверен CI, а не из того, что стабилен в день
# пересборки. Обновить — аргументом: --build-arg RUST=1.101.0
RUN curl -sSf https://sh.rustup.rs -o /tmp/rustup-init.sh \
 && sh /tmp/rustup-init.sh -y --profile minimal --default-toolchain "$RUST" \
 && rm -f /tmp/rustup-init.sh

WORKDIR /src
# rust-toolchain.toml не попадает в контекст (.dockerignore): иначе rustup
# качал бы ещё и stable — ту самую версию, которой здесь закреплять не хочется.
COPY . .

# --locked: версии зависимостей — ровно как в Cargo.lock, без пересчёта.
# Реестр и каталог сборки живут в кэше BuildKit: пересборка после правки
# занимает минуты, а не полный прогон с нуля.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p gyrfalcon-mcp \
 && cp target/release/gyrfalcon /gyrfalcon \
 && strip /gyrfalcon

# Проверка на месте: бинарь стартует на чистом Debian 11 — без компилятора,
# в том окружении, где будет работать.
FROM --platform=linux/amd64 debian:11@sha256:6f519a81440354a85eb592c5f32109ab80605f6b892455983a6f618bf87fabe9
COPY --from=build /gyrfalcon /usr/local/bin/gyrfalcon
# Сборка завершается только тем бинарём, который запускается: отсюда он не
# выйдет с символом glibc, которого в Debian 11 нет.
RUN gyrfalcon --version
ENTRYPOINT ["/usr/local/bin/gyrfalcon"]
CMD ["--version"]
