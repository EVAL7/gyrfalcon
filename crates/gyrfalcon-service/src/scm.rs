//! Работа с диспетчером служб Windows. Существует только в сборке под Windows.

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows_service::service::{Service, ServiceAccess};
use windows_service::service_control_handler::ServiceStatusHandle;
use windows_service::{
    define_windows_service,
    service::{
        ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
        ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    },
    service_control_handler::{self, ServiceControlHandlerResult},
    service_dispatcher,
    service_manager::{ServiceManager, ServiceManagerAccess},
};

use crate::{
    коды, объяснить_код, проверить_имя, Остановка, Подготовить, Регистрация, Состояние, ТипЗапуска,
    Удаление, ЖДАТЬ_ОСТАНОВКИ,
};

/// При выключении системы ждать меньше: работа всё равно прервётся.
const ЖДАТЬ_ПРИ_ВЫКЛЮЧЕНИИ: Duration = Duration::from_secs(5);

/// Как часто переспрашивать SCM, пока служба меняет состояние.
const ОПРОС: Duration = Duration::from_millis(200);

/// Предел ожидания перехода «запущена → работает» и «остановить → остановлена».
const ЖДАТЬ_ПЕРЕХОДА: Duration = Duration::from_secs(30);

// Точка входа, которую зовёт SCM; попадает в таблицу диспетчера из `служить`.
define_windows_service!(ffi_service_main, главная_службы);

/// Состояние процесса службы.
///
/// Одно на процесс и в статике, потому что `service_main` SCM вызывает на
/// другой нити, чем `main`, а обработчик команд — на третьей. Передать его
/// через аргументы нельзя: у точки входа SCM свои.
struct Общее {
    /// Имя службы — им регистрируется обработчик команд.
    имя: OsString,
    /// Флаг остановки: поднимает обработчик команд по `Stop`.
    флаг: Arc<AtomicBool>,
    /// Сюда нить работы сообщает «закончил». Обработчик забирает приёмник,
    /// когда приходит `Stop`, и ждёт его с пределом.
    конец_отдать: Mutex<Option<Sender<()>>>,
    конец_взять: Mutex<Option<mpsc::Receiver<()>>>,
    /// Подготовка работы: разбор флагов и сборка сервера. Выполняется уже
    /// под SCM, чтобы отказ попал в журнал и в код выхода службы.
    подготовить: Mutex<Option<Box<Подготовить>>>,
}

static ОБЩЕЕ: OnceLock<Общее> = OnceLock::new();

/// Дескриптор для отчётов о состоянии: выдаётся регистрацией обработчика.
static ДЕСКРИПТОР: OnceLock<ServiceStatusHandle> = OnceLock::new();

/// Обработчик команд не дождался окончания работы — процесс завершается.
static ПРИНУДИТЕЛЬНО: AtomicBool = AtomicBool::new(false);

/// Сколько перезапусков и с какой задержкой готов SCM после сбоя.
///
/// Задержка нарастает: неисправность, которая не лечится перезапуском (порт
/// занят, каталог пропал), не должна превращаться в частый бесконечный цикл.
fn перезапуски() -> ServiceFailureActions {
    let перезапуск = |секунды: u64| ServiceAction {
        action_type: ServiceActionType::Restart,
        delay: Duration::from_secs(секунды),
    };
    ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86400)),
        reboot_msg: None,
        command: None,
        // Последнее действие повторяется: четвёртый и дальше сбои — раз в
        // пять минут.
        actions: Some(vec![перезапуск(30), перезапуск(60), перезапуск(300)]),
    }
}

fn отказ(имя: &str, ошибка: windows_service::Error) -> String {
    match ошибка {
        windows_service::Error::Winapi(e) => {
            объяснить_код(имя, e.raw_os_error().unwrap_or(0), &e.to_string())
        }
        иное => иное.to_string(),
    }
}

fn нет_такой(ошибка: &windows_service::Error) -> bool {
    matches!(
        ошибка,
        windows_service::Error::Winapi(e) if e.raw_os_error() == Some(коды::НЕТ_ТАКОЙ)
    )
}

fn уже_работает(ошибка: &windows_service::Error) -> bool {
    matches!(
        ошибка,
        windows_service::Error::Winapi(e) if e.raw_os_error() == Some(коды::УЖЕ_РАБОТАЕТ)
    )
}

fn менеджер(доступ: ServiceManagerAccess) -> Result<ServiceManager, String> {
    ServiceManager::local_computer(None::<&str>, доступ).map_err(|e| отказ("", e))
}

fn открыть(
    менеджер: &ServiceManager,
    имя: &str,
    доступ: ServiceAccess,
) -> Result<Service, String> {
    менеджер
        .open_service(имя, доступ)
        .map_err(|e| отказ(имя, e))
}

/// Замок, переживающий панику в другой нити.
///
/// Под ним список и флаги, а не полуписанный инвариант: отказывать остальным
/// нитям из-за одной упавшей значило бы оставить службу без остановки.
fn замок<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Отчёт о состоянии для SCM.
fn статус(
    состояние: ServiceState, код: u32, ждать: Duration
) -> ServiceStatus {
    let работает = matches!(состояние, ServiceState::Running);
    ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: состояние,
        // Остановку принимаем, только пока работаем: иначе SCM мог бы послать
        // `Stop` службе, которая ещё не поднялась.
        controls_accepted: if работает {
            ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: if код == 0 {
            ServiceExitCode::NO_ERROR
        } else {
            ServiceExitCode::ServiceSpecific(код)
        },
        checkpoint: 0,
        wait_hint: ждать,
        process_id: None,
    }
}

fn словами(состояние: ServiceState) -> &'static str {
    match состояние {
        ServiceState::Running => "работает",
        ServiceState::Stopped => "остановлена",
        ServiceState::StartPending => "запускается",
        ServiceState::StopPending => "останавливается",
        ServiceState::Paused => "приостановлена",
        ServiceState::ContinuePending => "возобновляется",
        ServiceState::PausePending => "приостанавливается",
    }
}

/// Код выхода службы, если она остановилась с ошибкой.
fn код_выхода(статус: &ServiceStatus) -> Option<u32> {
    if !matches!(статус.current_state, ServiceState::Stopped) {
        return None;
    }
    match статус.exit_code {
        ServiceExitCode::Win32(0) | ServiceExitCode::ServiceSpecific(0) => None,
        ServiceExitCode::Win32(код) | ServiceExitCode::ServiceSpecific(код) => Some(код),
    }
}

fn остановилась(статус: &ServiceStatus) -> bool {
    matches!(статус.current_state, ServiceState::Stopped)
}

/// Дождаться от SCM состояния, удовлетворяющего `готово`.
///
/// Остановка по дороге — тоже исход: служба, которая завершилась, не дождавшись
/// нужного состояния, называется отказом, а не зависшим ожиданием.
fn дождаться(
    служба: &Service,
    имя: &str,
    что: &str,
    готово: impl Fn(&ServiceStatus) -> bool,
) -> Result<ServiceStatus, String> {
    let начало = Instant::now();
    loop {
        let статус = служба.query_status().map_err(|e| отказ(имя, e))?;
        if готово(&статус) {
            return Ok(статус);
        }
        if остановилась(&статус) {
            let почему = match код_выхода(&статус) {
                Some(код) => format!("с кодом выхода {код}"),
                None => "без кода ошибки".to_string(),
            };
            return Err(format!(
                "служба «{имя}» остановилась, не успев {что} ({почему}). \
                 Причина — в журнале службы; путь к нему называет gyrfalcon service status"
            ));
        }
        if начало.elapsed() > ЖДАТЬ_ПЕРЕХОДА {
            return Err(format!(
                "служба «{имя}» не перешла в состояние «{что}» за {} с; сейчас — {}",
                ЖДАТЬ_ПЕРЕХОДА.as_secs(),
                словами(статус.current_state)
            ));
        }
        thread::sleep(ОПРОС);
    }
}

pub fn установить(р: &Регистрация) -> Result<(), String> {
    проверить_имя(&р.имя)?;
    let менеджер =
        менеджер(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let сведения = ServiceInfo {
        name: OsString::from(&р.имя),
        display_name: OsString::from(crate::ОТОБРАЖАЕМОЕ_ИМЯ),
        service_type: ServiceType::OWN_PROCESS,
        start_type: match р.запуск {
            ТипЗапуска::Авто => ServiceStartType::AutoStart,
            ТипЗапуска::Вручную => ServiceStartType::OnDemand,
        },
        error_control: ServiceErrorControl::Normal,
        executable_path: р.бинарь.clone(),
        launch_arguments: р.аргументы.clone(),
        dependencies: vec![],
        account_name: р.учётка.имя_scm(&р.имя),
        account_password: None,
    };
    // CHANGE_CONFIG — право менять настройки, а START — требование SCM к
    // дескриптору, которым задают перезапуск при сбое (ChangeServiceConfig2:
    // «If the service controller handles the SC_ACTION_RESTART action,
    // hService must have the SERVICE_START access right»). Без START служба
    // создаётся, а действия при сбое получают «отказано в доступе».
    let служба = менеджер
        .create_service(
            &сведения,
            ServiceAccess::CHANGE_CONFIG | ServiceAccess::START,
        )
        .map_err(|e| отказ(&р.имя, e))?;
    // Служба уже зарегистрирована: отказ настройки обязан сказать, что
    // снята она не была, — иначе следующая установка услышит «уже установлена»
    // и не поймёт, откуда та взялась. Настроек несколько: отказ называет ту,
    // что не прошла, — по общему «отказано в доступе» причину не найти.
    let не_настроена = |что: &str, e: windows_service::Error| {
        format!(
            "служба «{}» зарегистрирована, но не настроена ({}): {}. \
             Снять: gyrfalcon service uninstall",
            р.имя,
            что,
            отказ(&р.имя, e)
        )
    };
    служба
        .set_description(&р.описание)
        .map_err(|e| не_настроена("описание", e))?;
    служба
        .update_failure_actions(перезапуски())
        .map_err(|e| не_настроена("действия при сбое", e))?;
    служба
        .set_failure_actions_on_non_crash_failures(true)
        .map_err(|e| не_настроена("действия при сбое без аварийного выхода", e))
}

pub fn удалить(имя: &str) -> Result<Удаление, String> {
    проверить_имя(имя)?;
    let менеджер = менеджер(ServiceManagerAccess::CONNECT)?;
    let доступ = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;
    let служба = открыть(&менеджер, имя, доступ)?;
    let работала = служба
        .query_status()
        .map(|s| !остановилась(&s))
        .map_err(|e| отказ(имя, e))?;
    if работала {
        служба.stop().map_err(|e| отказ(имя, e))?;
        дождаться(&служба, имя, "остановиться", остановилась)?;
    }
    служба.delete().map_err(|e| отказ(имя, e))?;
    // Запись уходит из SCM, только когда закрыты все дескрипторы службы —
    // наш закрывается здесь, чужие (оснастка «Службы») могут держать дальше.
    drop(служба);
    let начало = Instant::now();
    loop {
        match менеджер.open_service(имя, ServiceAccess::QUERY_STATUS) {
            Ok(держат) => drop(держат),
            Err(e) if нет_такой(&e) => {
                return Ok(Удаление {
                    работала,
                    снята: true,
                })
            }
            Err(e) => return Err(отказ(имя, e)),
        }
        if начало.elapsed() > Duration::from_secs(5) {
            return Ok(Удаление {
                работала,
                снята: false,
            });
        }
        thread::sleep(ОПРОС);
    }
}

pub fn пустить(имя: &str) -> Result<(), String> {
    проверить_имя(имя)?;
    let менеджер = менеджер(ServiceManagerAccess::CONNECT)?;
    let доступ = ServiceAccess::QUERY_STATUS | ServiceAccess::START;
    let служба = открыть(&менеджер, имя, доступ)?;
    // «Уже работает» — не отказ: цель достигнута, каким бы путём.
    if let Err(e) = служба.start::<&str>(&[]) {
        if !уже_работает(&e) {
            return Err(отказ(имя, e));
        }
    }
    дождаться(
        &служба,
        имя,
        "начать работать",
        |s| matches!(s.current_state, ServiceState::Running),
    )?;
    Ok(())
}

pub fn остановить(имя: &str) -> Result<bool, String> {
    проверить_имя(имя)?;
    let менеджер = менеджер(ServiceManagerAccess::CONNECT)?;
    let доступ = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP;
    let служба = открыть(&менеджер, имя, доступ)?;
    if остановилась(&служба.query_status().map_err(|e| отказ(имя, e))?) {
        return Ok(false);
    }
    служба.stop().map_err(|e| отказ(имя, e))?;
    дождаться(&служба, имя, "остановиться", остановилась)?;
    Ok(true)
}

pub fn состояние(имя: &str) -> Result<Состояние, String> {
    проверить_имя(имя)?;
    let менеджер = менеджер(ServiceManagerAccess::CONNECT)?;
    let доступ = ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG;
    let служба = открыть(&менеджер, имя, доступ)?;
    let статус = служба.query_status().map_err(|e| отказ(имя, e))?;
    // Настройки — второстепенно: служба, у которой их не прочитать, всё
    // равно отвечает на главный вопрос — работает ли.
    let конфиг = служба.query_config().ok();
    Ok(Состояние {
        работает: matches!(статус.current_state, ServiceState::Running),
        состояние: словами(статус.current_state).into(),
        код_выхода: код_выхода(&статус),
        // SCM хранит путь и аргументы одной строкой — она и печатается.
        команда: конфиг
            .as_ref()
            .map(|k| k.executable_path.display().to_string())
            .unwrap_or_default(),
        учётка: конфиг
            .as_ref()
            .and_then(|k| k.account_name.as_ref())
            .map(|s| s.to_string_lossy().into_owned()),
        автоматически: конфиг
            .as_ref()
            .is_some_and(|k| matches!(k.start_type, ServiceStartType::AutoStart)),
    })
}

/// Направить стандартные потоки процесса в журнал.
///
/// SCM запускает службу без стандартных потоков, и Rust молча отбрасывает всё
/// напечатанное: без журнала отказ службы («порт занят», «каталога нет») было
/// бы негде узнать. `println!`/`eprintln!` при каждом выводе спрашивают
/// дескриптор у системы заново, поэтому подмены хватает на весь процесс,
/// включая код, который про службу не знает.
pub fn вести_журнал(путь: &Path) -> Result<(), String> {
    use std::os::windows::io::IntoRawHandle;
    use windows_sys::Win32::System::Console::{SetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};

    let файл = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(путь)
        .map_err(|e| format!("не открылся журнал {}: {e}", путь.display()))?;
    // Дескриптор закрывать нельзя: он живёт, пока живёт процесс.
    let дескриптор = файл.into_raw_handle();
    // SAFETY: оба вызова получают дескриптор только что открытого файла и
    // больше ничего не читают. Если второй не удастся, первый останется
    // применённым — это безвредно.
    unsafe {
        // Как все функции Win32, возвращающие BOOL: ноль — отказ, причина в
        // `GetLastError`.
        for поток in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            if SetStdHandle(поток, дескриптор) == 0 {
                return Err(format!(
                    "не направить поток {} в журнал {}: {}",
                    поток,
                    путь.display(),
                    std::io::Error::last_os_error()
                ));
            }
        }
    }
    Ok(())
}

/// Работать службой: отдать главный поток диспетчеру до остановки службы.
///
/// Вызывать из `main`: диспетчер ждёт точку входа на главном потоке процесса.
pub fn служить(
    имя: &str, подготовить: Box<Подготовить>
) -> Result<(), String> {
    проверить_имя(имя)?;
    let (конец_отдать, конец_взять) = mpsc::channel();
    let общее = Общее {
        имя: OsString::from(имя),
        флаг: Arc::new(AtomicBool::new(false)),
        конец_отдать: Mutex::new(Some(конец_отдать)),
        конец_взять: Mutex::new(Some(конец_взять)),
        подготовить: Mutex::new(Some(подготовить)),
    };
    ОБЩЕЕ
        .set(общее)
        .map_err(|_| "служба в этом процессе уже запущена".to_string())?;
    service_dispatcher::start(имя, ffi_service_main).map_err(|e| отказ(имя, e))
}

/// Точка входа службы: SCM вызывает её на отдельной нити.
fn главная_службы(_аргументы: Vec<OsString>) {
    let Some(общее) = ОБЩЕЕ.get() else {
        return;
    };
    let имя = общее.имя.to_string_lossy().into_owned();
    let дескриптор = match service_control_handler::register(&общее.имя, |событие| {
        обработать(событие)
    }) {
        Ok(дескриптор) => дескриптор,
        Err(e) => {
            eprintln!(
                "служба «{имя}» не зарегистрировала обработчик команд: {}",
                отказ(&имя, e)
            );
            return;
        }
    };
    let _ = ДЕСКРИПТОР.set(дескриптор);

    // Остановку могли прислать между стартом процесса и регистрацией
    // обработчика: флаг поднят, а работать уже нечего.
    if общее.флаг.load(Ordering::Acquire) {
        let _ =
            дескриптор.set_service_status(статус(ServiceState::Stopped, 0, Duration::ZERO));
        return;
    }

    let работа = match замок(&общее.подготовить)
        .take()
        .map(|подготовить| подготовить())
    {
        Some(Ok(работа)) => работа,
        Some(Err(причина)) => {
            eprintln!("служба «{имя}» не запущена: {причина}");
            let _ = дескриптор.set_service_status(статус(
                ServiceState::Stopped,
                1,
                Duration::ZERO,
            ));
            return;
        }
        None => {
            eprintln!("служба «{имя}»: работа не подготовлена");
            let _ = дескриптор.set_service_status(статус(
                ServiceState::Stopped,
                1,
                Duration::ZERO,
            ));
            return;
        }
    };

    let нить = {
        let флаг = Arc::clone(&общее.флаг);
        thread::spawn(move || {
            let итог = работа.выполнить(Остановка::из_флага(флаг));
            // Сообщить обработчику команд, что ждать больше нечего.
            if let Some(отдать) = замок(&общее.конец_отдать).take() {
                let _ = отдать.send(());
            }
            итог
        })
    };

    if let Err(e) =
        дескриптор.set_service_status(статус(ServiceState::Running, 0, Duration::ZERO))
    {
        eprintln!("служба «{имя}» не отчиталась о запуске: {}", отказ(&имя, e));
    }

    // Не `join`: обработчик команд может решить, что работа не остановится
    // сама, — и тогда процесс нужно завершить отсюда, не дожидаясь нити.
    while !нить.is_finished() && !ПРИНУДИТЕЛЬНО.load(Ordering::Acquire) {
        thread::sleep(Duration::from_millis(50));
    }
    if !нить.is_finished() {
        // Код выхода нулевой: остановку попросил человек, и перезапуск по
        // коду ошибки отменил бы его решение.
        let _ =
            дескриптор.set_service_status(статус(ServiceState::Stopped, 0, Duration::ZERO));
        std::process::exit(0);
    }

    let код = match нить.join() {
        Ok(Ok(())) => 0,
        Ok(Err(причина)) => {
            eprintln!("служба «{имя}» остановлена с ошибкой: {причина}");
            1
        }
        Err(_) => {
            eprintln!("работа службы «{имя}» упала паникой");
            101
        }
    };
    if let Err(e) =
        дескриптор.set_service_status(статус(ServiceState::Stopped, код, Duration::ZERO))
    {
        eprintln!(
            "служба «{имя}» не отчиталась об остановке: {}",
            отказ(&имя, e)
        );
    }
}

/// Обработчик команд SCM.
///
/// Без захвата: по `Stop` библиотека освобождает замыкание, а `Interrogate`
/// может прийти следом. Замыкание, которое ничего не захватывает, не держит
/// памяти — и освобождать нечего.
fn обработать(событие: ServiceControl) -> ServiceControlHandlerResult {
    match событие {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let ждать = if matches!(событие, ServiceControl::Shutdown) {
                ЖДАТЬ_ПРИ_ВЫКЛЮЧЕНИИ
            } else {
                ЖДАТЬ_ОСТАНОВКИ
            };
            let Some(общее) = ОБЩЕЕ.get() else {
                return ServiceControlHandlerResult::NoError;
            };
            общее.флаг.store(true, Ordering::Release);
            if let Some(дескриптор) = ДЕСКРИПТОР.get() {
                // С запасом к собственному ожиданию: пока подсказка не
                // истекла, SCM не считает службу зависшей.
                let pending =
                    статус(ServiceState::StopPending, 0, ждать + Duration::from_secs(5));
                if let Err(e) = дескриптор.set_service_status(pending) {
                    eprintln!("служба не отчиталась об остановке: {}", отказ("", e));
                }
            }
            // Ждёт только первый `Stop`: приёмник один, и повторный вызов
            // (SCM шлёт `Stop` снова, пока служба не сообщит «остановлена»)
            // просто выходит.
            if let Some(взять) = замок(&общее.конец_взять).take() {
                if взять.recv_timeout(ждать) == Err(mpsc::RecvTimeoutError::Timeout) {
                    eprintln!(
                        "служба не остановилась за {} с — процесс завершается принудительно, \
                         идущий вызов прерван",
                        ждать.as_secs()
                    );
                    ПРИНУДИТЕЛЬНО.store(true, Ordering::Release);
                }
            }
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    }
}
