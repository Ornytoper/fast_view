# Вендоренные зависимости

## unity-rs-core

`unity-rs-core/` — копия [unity-rs](https://github.com/seiunx-dev/unity-rs)
0.6.3 (MIT, см. `unity-rs-core/LICENSE`), читателя Unity-ассетов.

Зачем вендорим, а не берём с crates.io: версия 0.6.3 (и master на момент
вендоринга) отказывается открывать `SerializedFile` формата **v23**, который
использует Unity 6.x (`6000.6` в тестовой сборке). Отличие v23 от v22 —
только сериализация type tree (блоб с хэшем перед деревом), раскладка
заголовка и таблиц та же, поэтому патч минимален:

- `src/serialized_file.rs`: добавлена константа
  `SerializedFileFormatVersion::TYPE_TREE_BLOBS = Self(23)`;
- `src/serialized.rs`: проверка версии в `validate_serialized_format`
  сравнивается с `TYPE_TREE_BLOBS` вместо `LARGE_FILES_SUPPORT`.

Всё остальное в крейте — без изменений, чтобы обновление было механическим:

1. скачать новую версию с crates.io (`cargo download`, `curl .../download`);
2. распаковать в `unity-rs-core/`, удалить `Cargo.lock`, дописать `[workspace]`;
3. перенести две строки патча (если upstream ещё не поддержал v23);
4. проверить `cargo test -p fastview-core`.

Крейт объявлен в корневом `Cargo.toml` как `[patch.crates-io]` и исключён из
воркспейса (`exclude`), чтобы `cargo test` в корне не запускал его 590 тестов.

Ограничения, которые снимаются только на стороне вызывающего кода
(`AssetLoadOptions`): лимит на размер одного входа (`data.unity3d` бывает
~700 МБ) и суммарный распакованный размер.

Лицензия MIT совместима с GPL-2.0-only приложения.
