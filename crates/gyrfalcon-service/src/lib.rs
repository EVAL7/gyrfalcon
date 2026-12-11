//! Служба Windows: установка, снятие и работа под диспетчером служб (SCM).
//!
//! # Зачем это в самом бинаре
//!
//! `serve --http` — обычный консольный процесс: его должен кто-то запустить,
//! и он живёт, пока живёт сеанс. Служба стартует при загрузке системы без
//! вошедшего пользователя и перезапускается диспетчером служб (SCM) после
//! сбоя.
//!
//! Консольное приложение само с SCM не разговаривает: процесс обязан вызвать
//! `StartServiceCtrlDispatcher` и отчитываться о своём состоянии. Это делает
//! данный крейт — остальной код сервера про Windows не знает.
//!
//! # Конфигурация службы — её командная строка
//!
//! [`установить`] записывает в SCM путь к бинарю и аргументы запуска.
//! Отдельного файла настроек нет: то, чем служба запущена, видно в `sc qc` и
//! в `gyrfalcon service status`. Это то же правило, что у `serve`: поведение
//! задаётся флагами, потому что флаг виден в конфигурации, которая его
//! запускает.
//!
//! # Что здесь НЕ делается
//!
//! - **Права на файлы не раздаются.** Служба от `LocalService` читает только
//!   то, что ей открыто; давать доступ к индексам и исходникам — решение
//!   человека. Установщик после запуска спрашивает сервер, что ему недоступно,
//!   и называет каталог.
//! - **Учётные записи с паролем не принимаются.** Пароль в командной строке
//!   оседает в истории оболочки, а SCM хранит его в реестре. Такая запись
//!   подключается к службе средствами Windows (`sc.exe config … obj= …`).
//!
//! # Почему крейт отдельный
//!
//! В нём нет ни SQLite, ни грамматик — только Rust и обвязка Win32. Поэтому
//! его можно проверить сборкой под цель Windows там, где остальная часть
//! проекта под эту цель не собирается, а отказ «не Windows» остаётся одной
//! строкой, а не россыпью `#[cfg]` по серверу.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

#[cfg(windows)]
mod scm;
#[cfg(not(windows))]
mod stub;

#[cfg(windows)]
pub use scm::{
    вести_журнал, остановить, пустить, служить, состояние, удалить, установить
};
#[cfg(not(windows))]
pub use stub::{
    вести_журнал, остановить, пустить, служить, состояние, удалить, установить
};

/// Имя службы по умолчанию.
pub const ИМЯ_ПО_УМОЛЧАНИЮ: &str = "gyrfalcon";

/// Имя службы в списке служб.
pub const ОТОБРАЖАЕМОЕ_ИМЯ: &str = "gyrfalcon (MCP)";

/// Имя файла журнала службы.
pub const ЖУРНАЛ: &str = "gyrfalcon-service.log";

/// Сколько службе даётся на остановку: доработать идущие вызовы и выйти.
///
/// После этого процесс завершается принудительно. Долгий вызов идёт минуту
/// и больше (`grep` без `module` на 30 тыс. модулей), а держать из-за него
/// остановку бессрочно — значит не дать службе перезапуститься вовсе.
pub const ЖДАТЬ_ОСТАНОВКИ: Duration = Duration::from_secs(20);

/// Коды Win32, которые переводятся в понятный отказ вместо «OS Error 1073».
///
/// Числа продублированы, а не взяты из `windows-sys`, чтобы разбор отказа
/// проверялся тестом на любой системе; под Windows тест сверяет их с
/// первоисточником.
pub mod коды {
    /// `ERROR_ACCESS_DENIED`: чаще всего — консоль без прав администратора.
    pub const НЕТ_ДОСТУПА: i32 = 5;
    /// `ERROR_SERVICE_ALREADY_RUNNING`.
    pub const УЖЕ_РАБОТАЕТ: i32 = 1056;
    /// `ERROR_SERVICE_NOT_ACTIVE`.
    pub const НЕ_ЗАПУЩЕНА: i32 = 1062;
    /// `ERROR_SERVICE_DOES_NOT_EXIST`.
    pub const НЕТ_ТАКОЙ: i32 = 1060;
    /// `ERROR_FAILED_SERVICE_CONTROLLER_CONNECT`: процесс запущен не SCM.
    pub const SCM_НЕ_ЖДЁТ: i32 = 1063;
    /// `ERROR_SERVICE_MARKED_FOR_DELETE`.
    pub const ПОМЕЧЕНА_НА_УДАЛЕНИЕ: i32 = 1072;
    /// `ERROR_SERVICE_ALREADY_EXISTS`.
    pub const УЖЕ_ЕСТЬ: i32 = 1073;
}

/// Учётная запись, от которой работает служба.
///
/// Все три встроенные и виртуальная обходятся без пароля. `LocalService` —
/// умолчание: сервер читает чужой код и отвечает по HTTP без
/// аутентификации, поэтому прав ему нужно столько же, сколько образу в
/// контейнере, то есть минимум.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum УчётнаяЗапись {
    /// `NT AUTHORITY\LocalService`: чтение там, где открыто; в сети — аноним.
    LocalService,
    /// `NT AUTHORITY\LocalSystem`: полные права на машине.
    LocalSystem,
    /// `NT AUTHORITY\NetworkService`: как LocalService, но в сеть ходит от
    /// имени машины — нужно, когда индексы или исходники лежат на общем
    /// ресурсе.
    NetworkService,
    /// `NT SERVICE\<имя>`: отдельная виртуальная запись для этой службы.
    Виртуальная,
}

impl УчётнаяЗапись {
    /// Разобрать значение флага `--account`.
    pub fn разобрать(текст: &str, имя_службы: &str) -> Result<Self, String> {
        let как_есть = |что: &str| {
            format!(
                "неизвестная учётная запись '{текст}': {что} \
                 (localservice | localsystem | networkservice | NT SERVICE\\{имя_службы})"
            )
        };
        // Обратный слэш — признак записи вида `NT SERVICE\\…` или `DOMEN\\пользователь`.
        if текст.contains('\\') {
            let своя = format!("NT SERVICE\\{имя_службы}");
            if текст.eq_ignore_ascii_case(&своя) {
                return Ok(Self::Виртуальная);
            }
            return Err(как_есть(
                "с паролем запись не подключается: задайте её средствами Windows — \
                 sc.exe config",
            ));
        }
        match текст.to_ascii_lowercase().as_str() {
            "localservice" => Ok(Self::LocalService),
            "localsystem" | "system" => Ok(Self::LocalSystem),
            "networkservice" => Ok(Self::NetworkService),
            _ => Err(как_есть("допустимо")),
        }
    }

    /// Имя записи в том виде, в каком его ждёт SCM; `None` — LocalSystem.
    pub fn имя_scm(&self, имя_службы: &str) -> Option<OsString> {
        match self {
            Self::LocalService => Some(OsString::from("NT AUTHORITY\\LocalService")),
            Self::LocalSystem => None,
            Self::NetworkService => Some(OsString::from("NT AUTHORITY\\NetworkService")),
            Self::Виртуальная => {
                Some(OsString::from(format!("NT SERVICE\\{имя_службы}")))
            }
        }
    }

    /// Как запись называется для человека — в план и в статус.
    pub fn название(&self, имя_службы: &str) -> String {
        match self {
            Self::LocalService => "NT AUTHORITY\\LocalService".into(),
            Self::LocalSystem => "LocalSystem".into(),
            Self::NetworkService => "NT AUTHORITY\\NetworkService".into(),
            Self::Виртуальная => format!("NT SERVICE\\{имя_службы}"),
        }
    }
}

/// Когда система запускает службу сама.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ТипЗапуска {
    /// При загрузке системы.
    Авто,
    /// Только руками: `gyrfalcon service start`.
    Вручную,
}

impl ТипЗапуска {
    pub fn разобрать(текст: &str) -> Result<Self, String> {
        match текст {
            "auto" => Ok(Self::Авто),
            "manual" => Ok(Self::Вручную),
            иное => Err(format!("неизвестный тип запуска '{иное}': auto | manual")),
        }
    }

    pub fn название(&self) -> &'static str {
        match self {
            Self::Авто => "при загрузке системы",
            Self::Вручную => "вручную",
        }
    }
}

/// Годится ли строка в имя службы.
///
/// Имя идёт в командную строку запуска и в таблицу диспетчера, поэтому набор
/// закрыт: латиница, цифры, `-` и `_`. Кириллица и пробелы SCM допускает, но
/// каждое такое имя — ещё один способ получить службу, которую нельзя найти
/// в командной строке.
pub fn проверить_имя(имя: &str) -> Result<(), String> {
    let годится = !имя.is_empty()
        && имя.len() <= 256
        && имя
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if годится {
        return Ok(());
    }
    Err(format!(
        "недопустимое имя службы '{имя}': нужны латиница, цифры, '-' или '_' (1–256 знаков)"
    ))
}

/// Перевести код ошибки SCM в понятный отказ.
///
/// `os` — текст самой Windows: он локализован и при незнакомом коде остаётся
/// единственным источником причины.
pub fn объяснить_код(имя: &str, код: i32, os: &str) -> String {
    match код {
        коды::НЕТ_ДОСТУПА => {
            format!("нужны права администратора: запустите терминал от имени администратора ({os})")
        }
        коды::НЕТ_ТАКОЙ => format!("служба «{имя}» не установлена"),
        коды::ПОМЕЧЕНА_НА_УДАЛЕНИЕ => format!(
            "служба «{имя}» помечена на удаление, но её ещё держит открытый дескриптор: \
             закройте оснастку «Службы» и диспетчер задач, затем повторите ({os})"
        ),
        коды::УЖЕ_ЕСТЬ => format!(
            "служба «{имя}» уже установлена. Изменить параметры: \
             gyrfalcon service uninstall, затем install заново"
        ),
        коды::SCM_НЕ_ЖДЁТ => {
            "`service run` запускает диспетчер служб Windows, а не человек: \
             руками сервер поднимают командой serve --http"
                .into()
        }
        коды::УЖЕ_РАБОТАЕТ => format!("служба «{имя}» уже работает"),
        коды::НЕ_ЗАПУЩЕНА => format!("служба «{имя}» не запущена"),
        иной => format!("{os} (код {иной})"),
    }
}

/// Что регистрируется в SCM.
#[derive(Debug, Clone)]
pub struct Регистрация {
    /// Имя службы: латиница, цифры, `-`, `_`.
    pub имя: String,
    /// Описание в списке служб.
    pub описание: String,
    /// Как запускается при загрузке.
    pub запуск: ТипЗапуска,
    /// От чьего имени работает.
    pub учётка: УчётнаяЗапись,
    /// Путь к бинарю — тот самый, из которого ставят.
    pub бинарь: PathBuf,
    /// Аргументы запуска после пути: то, что SCM передаст процессу.
    pub аргументы: Vec<OsString>,
}

/// Чем кончилось снятие службы.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Удаление {
    /// Работала ли служба в момент снятия.
    pub работала: bool,
    /// Исчезла ли из SCM сразу. `false` — помечена на удаление и держится
    /// открытым дескриптором (открыта оснастка «Службы»).
    pub снята: bool,
}

/// Состояние службы по данным SCM.
#[derive(Debug, Clone)]
pub struct Состояние {
    /// Работает ли служба прямо сейчас.
    pub работает: bool,
    /// Состояние словами: «работает», «остановлена», «запускается».
    pub состояние: String,
    /// Код выхода, если служба остановилась с ошибкой.
    pub код_выхода: Option<u32>,
    /// Командная строка службы целиком: путь и аргументы.
    pub команда: String,
    /// От чьего имени работает, если SCM её назвал.
    pub учётка: Option<String>,
    /// Запускается ли сама при загрузке системы.
    pub автоматически: bool,
}

/// Флаг остановки: его поднимает SCM, работа обязана вернуться.
#[derive(Clone)]
pub struct Остановка {
    флаг: Arc<AtomicBool>,
}

impl Остановка {
    /// Создать не поднятый флаг — для тестов работы без SCM.
    pub fn новый() -> Self {
        Self::из_флага(Arc::new(AtomicBool::new(false)))
    }

    /// Тот же флаг, которым управляет SCM, — для работы под диспетчером.
    pub(crate) fn из_флага(флаг: Arc<AtomicBool>) -> Self {
        Self { флаг }
    }

    /// Просили ли остановиться.
    pub fn запрошена(&self) -> bool {
        self.флаг.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Тот же флаг — для кода, который ждёт `Arc<AtomicBool>`.
    pub fn флаг(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.флаг)
    }

    /// Подождать просьбы остановиться; `true` — дождались.
    pub fn ждать(&self, предел: Duration) -> bool {
        let начало = std::time::Instant::now();
        while !self.запрошена() {
            if начало.elapsed() >= предел {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}

impl Default for Остановка {
    fn default() -> Self {
        Self::новый()
    }
}

/// Работа службы: то, что выполняет процесс, пока его не попросят остановиться.
///
/// `выполнить` обязано вернуться, когда поднят флаг `стоп`, — иначе по
/// истечении [`ЖДАТЬ_ОСТАНОВКИ`] процесс завершится принудительно.
pub trait Работа: Send + 'static {
    fn выполнить(self: Box<Self>, стоп: Остановка) -> Result<(), String>;
}

/// Подготовить работу внутри процесса службы.
///
/// Вызывается уже под SCM и уже с перенаправленным журналом: то, что сервер
/// не собрался, попадает в журнал и в код выхода службы, а не теряется.
pub type Подготовить = dyn FnOnce() -> Result<Box<dyn Работа>, String> + Send + 'static;

#[cfg(test)]
mod tests {
    use super::*;

    fn имя(запись: УчётнаяЗапись) -> Option<String> {
        запись
            .имя_scm("gyrfalcon")
            .map(|s| s.to_string_lossy().into_owned())
    }

    #[test]
    fn имя_службы_закрытым_набором() {
        assert!(проверить_имя("gyrfalcon").is_ok());
        assert!(проверить_имя("gyrfalcon-test_42").is_ok());
        for плохое in ["", "с пробелом", "гирфалькон", "a/b", "a\\b", "a.b", "a:b"]
        {
            assert!(проверить_имя(плохое).is_err(), "{плохое}");
        }
        assert!(проверить_имя(&"x".repeat(257)).is_err());
    }

    #[test]
    fn учётная_запись_разбирается_и_не_принимает_парольные() {
        assert_eq!(
            УчётнаяЗапись::разобрать("LocalService", "gyrfalcon").unwrap(),
            УчётнаяЗапись::LocalService
        );
        assert_eq!(
            УчётнаяЗапись::разобрать("system", "gyrfalcon").unwrap(),
            УчётнаяЗапись::LocalSystem
        );
        assert_eq!(
            УчётнаяЗапись::разобрать("networkservice", "gyrfalcon").unwrap(),
            УчётнаяЗапись::NetworkService
        );
        assert_eq!(
            УчётнаяЗапись::разобрать("NT SERVICE\\gyrfalcon", "gyrfalcon").unwrap(),
            УчётнаяЗапись::Виртуальная
        );
        // Чужое имя — уже не виртуальная запись этой службы.
        assert!(УчётнаяЗапись::разобрать("NT SERVICE\\другая", "gyrfalcon").is_err());
        // Запись с паролем: отказ называет способ, а не молчит.
        let отказ = УчётнаяЗапись::разобрать("DOMAIN\\ivan", "gyrfalcon").unwrap_err();
        assert!(отказ.contains("sc.exe config"), "{отказ}");
        assert!(УчётнаяЗапись::разобрать("ivan", "gyrfalcon").is_err());
    }

    #[test]
    fn имена_scm_без_пароля() {
        assert_eq!(
            имя(УчётнаяЗапись::LocalService).as_deref(),
            Some("NT AUTHORITY\\LocalService")
        );
        assert_eq!(имя(УчётнаяЗапись::LocalSystem), None);
        assert_eq!(
            имя(УчётнаяЗапись::Виртуальная).as_deref(),
            Some("NT SERVICE\\gyrfalcon")
        );
    }

    #[test]
    fn тип_запуска_два_значения() {
        assert_eq!(ТипЗапуска::разобрать("auto").unwrap(), ТипЗапуска::Авто);
        assert_eq!(
            ТипЗапуска::разобрать("manual").unwrap(),
            ТипЗапуска::Вручную
        );
        assert!(ТипЗапуска::разобрать("delayed").is_err());
    }

    #[test]
    fn отказы_переводятся_словами() {
        let отказ = объяснить_код("gyrfalcon", коды::НЕТ_ДОСТУПА, "Отказано в доступе");
        assert!(отказ.contains("администратора") && отказ.contains("Отказано в доступе"));
        assert!(объяснить_код("gyrfalcon", коды::НЕТ_ТАКОЙ, "").contains("не установлена"));
        assert!(объяснить_код("gyrfalcon", коды::УЖЕ_ЕСТЬ, "").contains("uninstall"));
        assert!(объяснить_код("gyrfalcon", коды::SCM_НЕ_ЖДЁТ, "").contains("serve --http"));
        // Незнакомый код не проглатывается: остаётся текст Windows и число.
        let незнакомый = объяснить_код("gyrfalcon", 9999, "что-то случилось");
        assert!(незнакомый.contains("что-то случилось") && незнакомый.contains("9999"));
    }

    #[test]
    fn остановка_ждёт_флага() {
        let стоп = Остановка::новый();
        assert!(!стоп.запрошена());
        assert!(
            !стоп.ждать(Duration::from_millis(60)),
            "флаг не поднят — вышли по времени, а не притворились, что дождались"
        );
        стоп
            .флаг()
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(стоп.запрошена());
        assert!(стоп.ждать(Duration::from_secs(5)));
    }

    /// Продублированные числа — не догадка: под Windows они сверяются с
    /// константами SDK. Тест живёт здесь же, чтобы новая константа не могла
    /// появиться без сверки.
    #[cfg(windows)]
    #[test]
    fn коды_совпадают_с_первоисточником() {
        use windows_sys::Win32::Foundation as f;
        assert_eq!(коды::НЕТ_ДОСТУПА as u32, f::ERROR_ACCESS_DENIED);
        assert_eq!(коды::УЖЕ_РАБОТАЕТ as u32, f::ERROR_SERVICE_ALREADY_RUNNING);
        assert_eq!(коды::НЕ_ЗАПУЩЕНА as u32, f::ERROR_SERVICE_NOT_ACTIVE);
        assert_eq!(коды::НЕТ_ТАКОЙ as u32, f::ERROR_SERVICE_DOES_NOT_EXIST);
        assert_eq!(
            коды::SCM_НЕ_ЖДЁТ as u32,
            f::ERROR_FAILED_SERVICE_CONTROLLER_CONNECT
        );
        assert_eq!(
            коды::ПОМЕЧЕНА_НА_УДАЛЕНИЕ as u32,
            f::ERROR_SERVICE_MARKED_FOR_DELETE
        );
        assert_eq!(коды::УЖЕ_ЕСТЬ as u32, f::ERROR_SERVICE_EXISTS);
    }
}
