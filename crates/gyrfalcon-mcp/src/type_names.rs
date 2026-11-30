//! Русская запись типов 1С в выдаче инструментов.
//!
//! # Зачем
//!
//! Индекс хранит типы так, как они записаны в XML-выгрузке, только без
//! пространства имён: `CatalogRef.Валюты`, `String`, `EnumRef.…`. Это внутренняя
//! запись платформы. Ни в Конфигураторе, ни в коде на встроенном языке её никто
//! не видит, и люди жаловались на отчёты агентов, где половина типов по-английски,
//! а синонимы по-русски (30.11.2026).
//!
//! # Почему при выдаче, а не в индексе
//!
//! На английскую запись завязаны нормализация ссылок (`refs.rs`), граф и
//! сохранённые SQL-запросы агентов. Хранение не меняется: переводится только то,
//! что уходит человеку и модели из `object` и `assist_bsl`. Сырой `sql` отдаёт
//! хранимую запись, и это названо в пометке карточки, иначе запрос
//! `attr_type = 'СправочникСсылка.X'` молча вернёт ноль строк.
//!
//! Незнакомое имя не переводится и не угадывается: остаётся как есть.

use serde_json::Value;

/// Виды объектов метаданных: английский префикс и русский.
///
/// Порядок важен: длинные префиксы раньше коротких (`ChartOfCharacteristicTypes`
/// раньше `ChartOf…`, `DocumentJournal` раньше `Document`).
const ВИДЫ: &[(&str, &str)] = &[
    ("ChartOfCharacteristicTypes", "ПланВидовХарактеристик"),
    ("ChartOfCalculationTypes", "ПланВидовРасчета"),
    ("ChartOfAccounts", "ПланСчетов"),
    ("InformationRegister", "РегистрСведений"),
    ("AccumulationRegister", "РегистрНакопления"),
    ("AccountingRegister", "РегистрБухгалтерии"),
    ("CalculationRegister", "РегистрРасчета"),
    ("DocumentJournal", "ЖурналДокументов"),
    ("BusinessProcess", "БизнесПроцесс"),
    ("ExchangePlan", "ПланОбмена"),
    ("DataProcessor", "Обработка"),
    ("Catalog", "Справочник"),
    ("Document", "Документ"),
    ("Constant", "Константа"),
    ("Report", "Отчет"),
    ("Enum", "Перечисление"),
    ("Task", "Задача"),
];

/// Суффиксы прикладных типов: `CatalogRef` = вид + `Ref`.
const СУФФИКСЫ: &[(&str, &str)] = &[
    ("RecordManager", "МенеджерЗаписи"),
    ("RecordSet", "НаборЗаписей"),
    ("RecordKey", "КлючЗаписи"),
    ("Selection", "Выборка"),
    ("Manager", "Менеджер"),
    ("Object", "Объект"),
    ("List", "Список"),
    ("Ref", "Ссылка"),
];

/// Типы, которые не раскладываются на вид и суффикс.
const ЦЕЛИКОМ: &[(&str, &str)] = &[
    ("String", "Строка"),
    ("Number", "Число"),
    ("Boolean", "Булево"),
    // В языке один тип `Дата`; дата, время или оба — квалификатор, не тип.
    ("Date", "Дата"),
    ("DateTime", "Дата"),
    ("ValueStorage", "ХранилищеЗначения"),
    ("UUID", "УникальныйИдентификатор"),
    ("AnyRef", "ЛюбаяСсылка"),
    ("DefinedType", "ОпределяемыйТип"),
    ("Characteristic", "Характеристика"),
    (
        "BusinessProcessRoutePointRef",
        "ТочкаМаршрутаБизнесПроцессаСсылка",
    ),
    ("StandardPeriod", "СтандартныйПериод"),
    ("StandardBeginningDate", "СтандартнаяДатаНачала"),
    ("TypeDescription", "ОписаниеТипов"),
    ("ValueTable", "ТаблицаЗначений"),
    ("ValueTree", "ДеревоЗначений"),
    ("ValueList", "СписокЗначений"),
    ("DynamicList", "ДинамическийСписок"),
    ("BinaryData", "ДвоичныеДанные"),
    ("SpreadsheetDocument", "ТабличныйДокумент"),
    ("FormattedString", "ФорматированнаяСтрока"),
    ("FormattedDocument", "ФорматированныйДокумент"),
    ("TextDocument", "ТекстовыйДокумент"),
    ("Picture", "Картинка"),
    ("Color", "Цвет"),
    ("Font", "Шрифт"),
    // Не «НаборКонстант»: так подсказывала память, справка вендора говорит иначе.
    ("ConstantsSet", "КонстантыНабор"),
    ("ReportBuilder", "ПостроительОтчета"),
    ("Chart", "Диаграмма"),
    (
        "DataCompositionSettingsComposer",
        "КомпоновщикНастроекКомпоновкиДанных",
    ),
    // Сознательно НЕ переводятся (30.11.2026): `ValueListType`, `SettingsComposer`,
    // `AnyIBRef` — имён типов с такой записью в справке платформы нет, а
    // сопоставление по догадке хуже честного английского.
];

/// Голова имени (до первой точки) по-русски, если она известна.
fn голова(англ: &str) -> Option<String> {
    if let Some((_, ру)) = ЦЕЛИКОМ.iter().find(|(en, _)| *en == англ) {
        return Some((*ру).to_string());
    }
    for (вид, вид_ру) in ВИДЫ {
        let Some(хвост) = англ.strip_prefix(вид) else {
            continue;
        };
        if let Some((_, суф_ру)) = СУФФИКСЫ.iter().find(|(суф, _)| *суф == хвост)
        {
            return Some(format!("{вид_ру}{суф_ру}"));
        }
    }
    None
}

/// Одно имя типа по-русски: `CatalogRef.Валюты` → `СправочникСсылка.Валюты`,
/// `String` → `Строка`. Незнакомое возвращается как есть.
pub fn тип_по_русски(t: &str) -> String {
    let (вид, имя) = match t.split_once('.') {
        Some((вид, имя)) => (вид, Some(имя)),
        None => (t, None),
    };
    match (голова(вид), имя) {
        (Some(ру), Some(имя)) => format!("{ру}.{имя}"),
        (Some(ру), None) => ру,
        (None, _) => t.to_string(),
    }
}

/// Значение колонки типа: одиночное имя или составной тип строкой-массивом
/// (`["CatalogRef.А", "CatalogRef.Б"]`, так он хранится в `attr_type`).
pub fn значение_типа_по_русски(v: &str) -> String {
    let s = v.trim();
    if s.starts_with('[') {
        if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(s) {
            let ру: Vec<Value> = a
                .iter()
                .map(|x| match x.as_str() {
                    Some(t) => Value::String(тип_по_русски(t)),
                    None => x.clone(),
                })
                .collect();
            return serde_json::to_string(&ру).unwrap_or_else(|_| v.to_string());
        }
        // Не разобралось — не трогаем: лучше английский, чем испорченный.
        return v.to_string();
    }
    тип_по_русски(s)
}

/// Перевести колонку типа в табличной выдаче `{columns, rows}` на месте.
pub fn перевести_колонку(таблица: &mut Value, колонка: &str) {
    let Some(i) = таблица["columns"]
        .as_array()
        .and_then(|к| к.iter().position(|c| c.as_str() == Some(колонка)))
    else {
        return;
    };
    let Some(строки) = таблица.get_mut("rows").and_then(Value::as_array_mut) else {
        return;
    };
    for ряд in строки {
        if let Some(ячейка) = ряд.get_mut(i) {
            if let Some(s) = ячейка.as_str() {
                *ячейка = Value::String(значение_типа_по_русски(s));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ссылочные_и_примитивы() {
        assert_eq!(
            тип_по_русски("CatalogRef.Валюты"),
            "СправочникСсылка.Валюты"
        );
        assert_eq!(
            тип_по_русски("EnumRef.СтатусыПланов"),
            "ПеречислениеСсылка.СтатусыПланов"
        );
        assert_eq!(
            тип_по_русски("ChartOfCharacteristicTypesRef.ВидыБюджетов"),
            "ПланВидовХарактеристикСсылка.ВидыБюджетов"
        );
        assert_eq!(
            тип_по_русски("InformationRegisterRecordKey.Цены"),
            "РегистрСведенийКлючЗаписи.Цены"
        );
        assert_eq!(
            тип_по_русски("DefinedType.ДенежнаяСуммаЛюбогоЗнака"),
            "ОпределяемыйТип.ДенежнаяСуммаЛюбогоЗнака"
        );
        assert_eq!(
            тип_по_русски("Characteristic.ВидыСубконтоКорпоративные"),
            "Характеристика.ВидыСубконтоКорпоративные"
        );
        assert_eq!(тип_по_русски("ConstantsSet"), "КонстантыНабор");
        assert_eq!(тип_по_русски("ValueListType"), "ValueListType");
        assert_eq!(тип_по_русски("String"), "Строка");
        assert_eq!(тип_по_русски("DateTime"), "Дата");
        assert_eq!(тип_по_русски("Boolean"), "Булево");
    }

    #[test]
    fn незнакомое_не_угадывается() {
        assert_eq!(тип_по_русски("SomethingNew.X"), "SomethingNew.X");
        assert_eq!(тип_по_русски("CatalogWeird.X"), "CatalogWeird.X");
    }

    #[test]
    fn составной_тип_остаётся_массивом() {
        assert_eq!(
            значение_типа_по_русски(r#"["CatalogRef.А", "DocumentRef.Б"]"#),
            r#"["СправочникСсылка.А","ДокументСсылка.Б"]"#
        );
        // Битый массив — без изменений.
        assert_eq!(значение_типа_по_русски("[CatalogRef.А"), "[CatalogRef.А");
    }

    #[test]
    fn колонка_переводится_остальное_не_трогается() {
        let mut т = json!({
            "columns": ["attr_name", "attr_type"],
            "rows": [["Валюта", "CatalogRef.Валюты"], ["Сумма", "Number", null], ["Пусто"]],
            "count": 3
        });
        перевести_колонку(&mut т, "attr_type");
        assert_eq!(т["rows"][0], json!(["Валюта", "СправочникСсылка.Валюты"]));
        assert_eq!(т["rows"][1][1], json!("Число"));
        assert_eq!(т["rows"][2], json!(["Пусто"]));
    }
}
