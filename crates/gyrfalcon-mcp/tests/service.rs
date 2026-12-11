//! Служба Windows изнутри: поставить настоящую службу, спросить её, снять.
//!
//! Тест настоящий — он идёт к диспетчеру служб (SCM), и SCM запускает
//! `gyrfalcon.exe` в сессии служб. Поэтому он помечен `ignore` и запускается
//! явно, под Windows и от администратора:
//!
//! ```text
//! cargo test -p gyrfalcon-mcp --test service -- --ignored
//! ```
//!
//! Без прав администратора тест падает с причиной, а не пропускается: его
//! запускают затем, чтобы узнать, работает ли служба, и «пропущено» читалось
//! бы как «работает».

#![cfg(windows)]

use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gyrfalcon_service::{
    self as scm, Регистрация, ТипЗапуска, УчётнаяЗапись
};

/// Поставленная служба: снимает себя сама, что бы ни случилось с проверками.
struct Поставленная(Option<String>);

impl Поставленная {
    fn снять(mut self) -> scm::Удаление {
        let имя = self.0.take().expect("снимают один раз");
        scm::удалить(&имя).expect("служба не снята")
    }
}

impl Drop for Поставленная {
    fn drop(&mut self) {
        if let Some(имя) = &self.0 {
            let _ = scm::удалить(имя);
        }
    }
}

/// Порт, свободный прямо сейчас: занять и отпустить.
fn свободный_порт() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("не занять порт")
        .local_addr()
        .expect("адрес порта")
        .port()
}

/// Один запрос `ping` серверу службы.
fn ping(адрес: SocketAddr) -> Result<(), String> {
    let mut поток = TcpStream::connect_timeout(&адрес, Duration::from_secs(2))
        .map_err(|e| format!("не подключиться к {адрес}: {e}"))?;
    let запрос = concat!(
        "POST /mcp HTTP/1.1\r\nHost: localhost\r\nContent-Length: 40\r\n",
        "Connection: close\r\n\r\n",
        "{\"jsonrpc\":\"2.0\",\"id\":0,\"method\":\"ping\"}"
    );
    поток
        .write_all(запрос.as_bytes())
        .map_err(|e| format!("не отправить запрос: {e}"))?;
    let mut ответ = String::new();
    поток
        .read_to_string(&mut ответ)
        .map_err(|e| format!("не прочитать ответ: {e}"))?;
    if ответ.contains("200 OK") {
        return Ok(());
    }
    Err(ответ.lines().next().unwrap_or("пустой ответ").to_string())
}

/// Ждать, пока служба начнёт отвечать: «работает» в SCM ещё не значит, что
/// порт слушается — сервер открывается мгновением позже.
fn дождаться_ответа(адрес: SocketAddr) {
    let начало = Instant::now();
    loop {
        match ping(адрес) {
            Ok(()) => return,
            Err(e) if начало.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(200));
                let _ = e;
            }
            Err(e) => panic!("служба не начала отвечать за 20 с: {e}"),
        }
    }
}

/// Что регистрируется в SCM. Одно и то же для первой и повторной установки:
/// вторая обязана отказать именно потому, что имя занято.
fn регистрация(
    имя: &str,
    индексы: &std::path::Path,
    журнал: &std::path::Path,
    порт: u16,
) -> Регистрация {
    Регистрация {
        имя: имя.to_string(),
        описание: "Служба для теста gyrfalcon: снимается сама".into(),
        // Вручную: след теста не должен остаться в автозагрузке машины.
        запуск: ТипЗапуска::Вручную,
        // LocalSystem, а не умолчание: каталог теста лежит во временном
        // каталоге пользователя, который LocalService не читает. Здесь
        // проверяется служба, а не права.
        учётка: УчётнаяЗапись::LocalSystem,
        бинарь: PathBuf::from(env!("CARGO_BIN_EXE_gyrfalcon")),
        аргументы: [
            "service",
            "run",
            "--name",
            имя,
            "--log",
            &журнал.display().to_string(),
            "--index-dir",
            &индексы.display().to_string(),
            "--http",
            "--port",
            &порт.to_string(),
        ]
        .map(OsString::from)
        .to_vec(),
    }
}

#[test]
#[ignore = "ставит настоящую службу Windows: нужны права администратора"]
fn служба_ставится_отвечает_и_снимается() {
    let имя = format!("gyrfalcon-test-{}", std::process::id());
    let каталог = std::env::temp_dir().join(&имя);
    let индексы = каталог.join("index");
    std::fs::create_dir_all(&индексы).expect("каталог индексов для теста");
    let журнал = каталог.join("gyrfalcon-service.log");
    let порт = свободный_порт();

    scm::установить(&регистрация(&имя, &индексы, &журнал, порт))
        .expect("служба не зарегистрирована");
    let служба = Поставленная(Some(имя.clone()));

    // Повторная установка не молчит и не затирает первую.
    let повтор = scm::установить(&регистрация(&имя, &индексы, &журнал, порт))
        .expect_err("повторная установка прошла");
    assert!(повтор.contains("уже установлена"), "{повтор}");

    scm::пустить(&имя).expect("служба не запущена");
    assert!(scm::состояние(&имя).expect("состояние").работает);
    дождаться_ответа(format!("127.0.0.1:{порт}").parse().expect("адрес"));

    // Остановка — штатная: SCM получил «остановлена», процесс завершился сам.
    assert!(scm::остановить(&имя).expect("служба не остановилась"));
    assert!(
        !scm::состояние(&имя).expect("состояние").работает,
        "после остановки всё ещё работает"
    );
    // Остановленную службу останавливать нечего — и это не отказ.
    assert!(!scm::остановить(&имя).expect("повторная остановка"));

    let итог = служба.снять();
    assert!(итог.снята, "служба осталась помеченной на удаление");
    let отказ = scm::состояние(&имя).expect_err("снятая служба ещё есть");
    assert!(отказ.contains("не установлена"), "{отказ}");

    let _ = std::fs::remove_dir_all(&каталог);
}
