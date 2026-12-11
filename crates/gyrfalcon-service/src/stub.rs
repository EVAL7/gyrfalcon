//! Ответ «не Windows» — той же формы, что настоящие функции.
//!
//! Заглушка возвращает ошибку, а не пустой результат: команда `service`
//! существует в любой сборке, и на Linux она обязана сказать, почему не
//! работает, — а не сделать вид, что служба поставилась.

use std::path::Path;

use crate::{Подготовить, Регистрация, Состояние, Удаление};

const НЕ_WINDOWS: &str = "служба Windows доступна только в сборке под Windows";

pub fn установить(
    _регистрация: &Регистрация
) -> Result<(), String> {
    Err(НЕ_WINDOWS.into())
}

pub fn удалить(_имя: &str) -> Result<Удаление, String> {
    Err(НЕ_WINDOWS.into())
}

pub fn пустить(_имя: &str) -> Result<(), String> {
    Err(НЕ_WINDOWS.into())
}

pub fn остановить(_имя: &str) -> Result<bool, String> {
    Err(НЕ_WINDOWS.into())
}

pub fn состояние(_имя: &str) -> Result<Состояние, String> {
    Err(НЕ_WINDOWS.into())
}

pub fn вести_журнал(_путь: &Path) -> Result<(), String> {
    Err(НЕ_WINDOWS.into())
}

pub fn служить(
    _имя: &str, _подготовить: Box<Подготовить>
) -> Result<(), String> {
    Err(НЕ_WINDOWS.into())
}
