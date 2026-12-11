//! Разбор флагов запуска сервера — один на `serve` и на `service`.
//!
//! Две команды с двумя копиями разбора разошлись бы с первой же правки:
//! флаг, добавленный в `serve`, молча не доходил бы до службы, и установленная
//! служба отвечала бы по другим настройкам, чем та же команда руками. Поэтому
//! разбор один; команда говорит лишь, подразумевается ли транспорт HTTP.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::{gitsync, mcp_http, registry, server::Server, tools};

/// Параметры транспорта HTTP.
#[derive(Debug, Clone, Default)]
pub struct Http {
    /// Интерфейс; `None` — петля, как у [`mcp_http::serve`].
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub workers: Option<usize>,
}

/// Всё, чем определяется работающий сервер.
#[derive(Debug, Clone)]
pub struct Запуск {
    pub источник: registry::Источник,
    pub профиль: tools::Profile,
    /// `--auto-update`: догонять индекс по изменившимся `.bsl`.
    pub авто: bool,
    /// `--git-sync <интервал>` (или `GYRFALCON_GIT_SYNC`).
    pub гит_синк: Option<Duration>,
    /// `--dict` (или `GYRFALCON_DICT`): словарь для автоматических пересборок.
    pub словарь: Option<PathBuf>,
    /// `--allow-rebuild`: инструмент `rebuild_index`.
    pub пересборка: bool,
    /// Потолок кэша векторов смыслового поиска, МБ.
    pub сем_кэш: usize,
    pub http: Http,
}

/// Разобрать флаги команды запуска.
///
/// `http_подразумевается` — у команды нет выбора транспорта (так у службы
/// Windows): тогда `--port`, `--bind` и `--workers` допустимы без `--http`.
/// Иначе они без `--http` — ошибка, а не молчание: человек их задал, а
/// слушать никто не начнёт.
pub fn разобрать(
    args: &[String],
    http_подразумевается: bool,
) -> Result<Запуск, String> {
    let mut db: Option<PathBuf> = None;
    let mut index_dir: Option<PathBuf> = None;
    let mut профиль = tools::Profile::All;
    // Выключена по умолчанию — как auto_index у образца: сборка трогает
    // файл, которым сервер отвечает, и включать её за человека нельзя.
    let mut авто = false;
    // Пересборка по вызову (`rebuild_index`) — выключена по тем же причинам
    // и сильнее: это запуск процесса на минуты всех ядер по просьбе агента.
    let mut пересборка = false;
    // Транспорт: stdio, пока не сказано иное. Порт отдельно от флага, чтобы
    // `--port` без `--http` не молчал, а был назван ошибкой.
    let mut http = http_подразумевается;
    let mut http_параметры = Http::default();
    // Векторы смыслового поиска в памяти. Включено для сервера и только для
    // него: он живёт долго, и перечитывать 580 тысяч векторов на каждый
    // `find` (1,4 из 1,8 с, замер 01.10.2026) дороже, чем держать их.
    let mut сем_кэш = 1536;
    // Автосинхронизация git: периодический pull --ff-only и обновление
    // индекса. Выключена по умолчанию — pull меняет чужую рабочую копию,
    // и решать это за человека нельзя.
    let mut флаг_гит_синка: Option<String> = None;
    // Словарь векторов для автоматических полных пересборок: без него
    // пересборка индекса, собранного со словарём, деградирует семантику
    // до random indexing — молча.
    let mut флаг_словаря: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--db" => {
                i += 1;
                db = Some(PathBuf::from(args.get(i).ok_or("--db без значения")?));
            }
            "--index-dir" => {
                i += 1;
                index_dir = Some(PathBuf::from(
                    args.get(i).ok_or("--index-dir без значения")?,
                ));
            }
            "--profile" => {
                i += 1;
                let v = args.get(i).ok_or("--profile без значения")?;
                профиль = tools::Profile::parse(v)
                    .ok_or_else(|| format!("неизвестный профиль '{v}': all | analysis | scout"))?;
            }
            "--auto-update" => авто = true,
            "--git-sync" => {
                i += 1;
                флаг_гит_синка = Some(
                    args.get(i)
                        .ok_or("--git-sync без значения (например: 15m)")?
                        .clone(),
                );
            }
            "--dict" => {
                i += 1;
                флаг_словаря = Some(PathBuf::from(args.get(i).ok_or("--dict без значения")?));
            }
            "--experimental" => tools::enable_experimental(),
            "--allow-rebuild" => пересборка = true,
            "--http" => http = true,
            "--port" => {
                i += 1;
                http_параметры.port = Some(
                    args.get(i)
                        .ok_or("--port без значения")?
                        .parse()
                        .map_err(|_| "--port: не число")?,
                );
            }
            "--bind" => {
                i += 1;
                http_параметры.bind = Some(args.get(i).ok_or("--bind без значения")?.clone());
            }
            "--workers" => {
                i += 1;
                http_параметры.workers = Some(
                    args.get(i)
                        .ok_or("--workers без значения")?
                        .parse()
                        .map_err(|_| "--workers: не число")?,
                );
            }
            "--semantic-cache-mb" => {
                i += 1;
                сем_кэш = args
                    .get(i)
                    .ok_or("--semantic-cache-mb без значения")?
                    .parse()
                    .map_err(|_| "--semantic-cache-mb: не число")?;
            }
            other => return Err(format!("неизвестный параметр: {other}")),
        }
        i += 1;
    }
    if !http {
        // Молча проглотить эти флаги значило бы соврать: человек их задал,
        // а слушать никто не начнёт.
        if http_параметры.port.is_some() {
            return Err("--port без --http: транспорт stdio порта не слушает. \
                 Нужен HTTP — добавьте --http"
                .into());
        }
        if http_параметры.bind.is_some() {
            return Err(
                "--bind без --http: транспорт stdio интерфейсов не слушает. \
                 Нужен HTTP — добавьте --http"
                    .into(),
            );
        }
        if http_параметры.workers.is_some() {
            return Err(
                "--workers без --http: транспорт stdio обслуживает одного клиента. \
                 Нужен HTTP — добавьте --http"
                    .into(),
            );
        }
    }
    let источник = registry::Источник::из_аргументов(db, index_dir)?;

    // Интервал синхронизации: флаг имеет приоритет, env — запасной путь
    // (в Docker/compose менять флаги перезапуском контейнера неудобно).
    // «off»/«0» в env — явное выключение, а не ошибка формата.
    let гит_синк = match флаг_гит_синка {
        Some(текст) => Some(gitsync::разобрать_интервал(&текст)?),
        None => match std::env::var("GYRFALCON_GIT_SYNC") {
            Ok(v) => match v.trim() {
                "" | "off" | "0" => None,
                иное => Some(gitsync::разобрать_интервал(иное)?),
            },
            Err(_) => None,
        },
    };
    // Словарь для автопересборки — тем же правилом: флаг > env.
    let словарь = флаг_словаря.or_else(|| {
        std::env::var("GYRFALCON_DICT")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(PathBuf::from)
    });
    if пересборка && профиль != tools::Profile::All {
        return Err(
            "--allow-rebuild без --profile all: rebuild_index — пишущая операция, \
             как delete_project, и выдаётся только профилю all"
                .into(),
        );
    }
    Ok(Запуск {
        источник,
        профиль,
        авто,
        гит_синк,
        словарь,
        пересборка,
        сем_кэш,
        http: http_параметры,
    })
}

impl Запуск {
    /// Собрать сервер: те же настройки, что и у `serve`.
    ///
    /// Берёт настройки по ссылке: тому, кто собирает, они нужны и после —
    /// запустить нить git-синхронизации, назвать адрес.
    pub fn собрать(&self) -> Result<Server, String> {
        gyrfalcon_index::semantic::set_cache_limit(self.сем_кэш);
        // Свой бинарь: пересборку ведёт та же версия, что и отвечает по индексу.
        let бинарь = if self.пересборка {
            Some(
                std::env::current_exe()
                    .map_err(|e| format!("путь к своему бинарю не узнать: {e}"))?,
            )
        } else {
            None
        };
        Ok(Server::new(self.источник.clone(), self.профиль)
            .с_автодосборкой(self.авто)
            .с_гит_синхронизацией(self.гит_синк)
            .со_словарём(self.словарь.clone())
            .с_пересборкой(бинарь))
    }

    /// Запустить нить git-синхронизации, если она включена.
    ///
    /// Стартует ДО транспорта: проекты открываются лениво, и поток должен
    /// увидеть каждый, который откроется позже.
    pub fn пустить_гит_синк(&self, сервер: &Server) {
        if let Some(интервал) = self.гит_синк {
            let _ручка = сервер.запустить_гит_синк();
            eprintln!(
                "git-синхронизация: каждые {}",
                gitsync::описать_интервал(интервал)
            );
        }
    }

    pub fn интерфейс(&self) -> &str {
        self.http.bind.as_deref().unwrap_or(mcp_http::ПЕТЛЯ)
    }

    pub fn порт(&self) -> u16 {
        self.http.port.unwrap_or(mcp_http::ПОРТ)
    }

    pub fn потоков(&self) -> usize {
        self.http.workers.unwrap_or(mcp_http::ПОТОКОВ)
    }

    /// Адрес, по которому сервер этой машины доступен с неё же.
    pub fn адрес(&self) -> Option<SocketAddr> {
        mcp_http::локальный_адрес(self.интерфейс(), self.порт())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Врем(PathBuf);
    impl Врем {
        fn новый() -> Self {
            let d = std::env::temp_dir().join(format!("gyrfalcon-launch-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
        fn флаги(&self) -> Vec<String> {
            vec!["--index-dir".into(), self.0.display().to_string()]
        }
    }
    impl Drop for Врем {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn порт_без_http_ошибка_только_там_где_транспорт_выбирают() {
        let d = Врем::новый();
        let mut флаги = d.флаги();
        флаги.push("--port".into());
        флаги.push("9000".into());
        // `serve`: transport stdio порта не слушает — отказ с причиной.
        let отказ = разобрать(&флаги, false).unwrap_err();
        assert!(отказ.contains("--port без --http"), "{отказ}");
        // Службе отвечать по HTTP больше некуда: тот же флаг допустим.
        let запуск = разобрать(&флаги, true).unwrap();
        assert_eq!(запуск.порт(), 9000);
    }

    #[test]
    fn умолчания_как_у_serve() {
        let d = Врем::новый();
        let запуск = разобрать(&d.флаги(), true).unwrap();
        assert_eq!(запуск.интерфейс(), "127.0.0.1");
        assert_eq!(запуск.порт(), mcp_http::ПОРТ);
        assert_eq!(запуск.потоков(), mcp_http::ПОТОКОВ);
        assert!(!запуск.авто && !запуск.пересборка);
        assert!(запуск.гит_синк.is_none() && запуск.словарь.is_none());
        assert_eq!(запуск.адрес(), Some("127.0.0.1:8788".parse().unwrap()));
    }

    #[test]
    fn неизвестный_флаг_не_глотается() {
        let d = Врем::новый();
        let mut флаги = d.флаги();
        флаги.push("--нет-такого".into());
        assert!(разобрать(&флаги, true)
            .unwrap_err()
            .contains("--нет-такого"));
    }

    #[test]
    fn пересборка_просит_профиль_all() {
        let d = Врем::новый();
        let mut флаги = d.флаги();
        флаги.extend(["--profile".into(), "scout".into(), "--allow-rebuild".into()]);
        assert!(разобрать(&флаги, true)
            .unwrap_err()
            .contains("--profile all"));
    }
}
