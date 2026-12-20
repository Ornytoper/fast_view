//! Регрессионный тест на реальном бандле с неизвестной версией Unity.
//!
//! CAB-файлы Addressables-бандлов с ревизией «5.x.x» резолвятся в версию
//! 0.0.0: такой бандл должен открываться, а все его объекты — читаться без
//! ошибок. Ранее это воспроизводилось временным example-ом диагностики.
//!
//! Файл лежит на съёмном диске, в CI его нет: при отсутствии пути тест
//! молча пропускается, пропуск не считается провалом.

use fastview_core::unity::{data_bundle, open_studio};
use std::path::Path;

const GAME_OBJECT_CLASS_ID: i32 = 1;

/// `_Data`-папка игры на съёмном диске: внутри неё `data.unity3d`.
const DATA_DIR: &str = "/Volumes/ADATA SD810/temp/222/World Of Sisters v0.56 (Linux)/World Of Sisters v0.56 (Linux)_Data";

#[test]
fn opens_real_bundle_with_unknown_unity_version() {
    let path = Path::new(DATA_DIR);
    if !path.exists() {
        eprintln!("пропуск: реальный бандл недоступен");
        return;
    }

    let bundle = data_bundle(path).expect("в папке сборки нет data.unity3d");
    let studio = open_studio(&bundle, u64::MAX)
        .expect("бандл с неизвестной версией Unity должен открываться");

    let mut total = 0_usize;
    let mut game_objects = 0_usize;
    for object in studio.objects() {
        if object.class_id() == GAME_OBJECT_CLASS_ID {
            game_objects += 1;
        }
        // Имя резолвится при загрузке коллекции; обращение к каждому объекту
        // проверяет, что ни один из них не приводит к панике или ошибке.
        let _ = object.name();
        total += 1;
    }

    assert!(
        total >= 400_000,
        "ожидали ≥ 400 000 объектов, получили {total}"
    );
    assert!(
        game_objects >= 130_000,
        "ожидали ≥ 130 000 GameObject, получили {game_objects}"
    );
}
