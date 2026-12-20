//! Unity3D: распознавание сборок Unity, обзор содержимого и распаковка
//! ресурсов.
//!
//! Превью намеренно дешёвое: для бандла (`data.unity3d`, `.unity3d`,
//! `.bundle`) читаются только заголовок `UnityFS` и каталог — без распаковки
//! serialized-файлов. Полный разбор (`Studio`) и экспорт PNG/спрайтов/аудио/
//! текста идут через `unity-rs-core` и запускаются только по команде
//! пользователя: на сборке в 690 МБ разбор занимает ~1 с и несколько
//! гигабайт памяти, что недопустимо для превью по Space.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use unity_rs_core::bundle::{BundleOpenOptions, UnityFsBundle};
use unity_rs_core::export::ExportOptions;
use unity_rs_core::loader::{AssetLoadLimits, AssetLoadOptions};
use unity_rs_core::source::Region;
use unity_rs_core::studio::Studio;

use crate::archive_extract::ExtractProgress;
use crate::classify::extension;
use crate::formats::{ArchiveData, ArchiveEntry, MAX_ARCHIVE_ENTRIES};

/// Расширения контейнеров и serialized-файлов Unity.
///
/// Потоковые `.resS`/`.resource` сюда не входят: это сырые стримы внутри
/// бандла, по отдельности они не ассеты. `.unitypackage` — обычный tar.gz,
/// его место в архивном пути.
pub const UNITY_EXTS: &[&str] = &["unity3d", "unityweb", "unityraw", "bundle", "assets"];

/// Подписи контейнеров Unity (первые байты файла).
const SIGNATURES: &[&str] = &["UnityFS", "UnityWeb", "UnityRaw", "UnityArchive"];

/// Бандл, в который Windows/macOS/Linux-сборка складывает все ассеты.
pub const DATA_BUNDLE: &str = "data.unity3d";

/// Больше этого вход в превью не разбираем: `Studio` держит содержимое
/// бандла в памяти целиком.
const MAX_PREVIEW_INPUT: u64 = 1024 * 1024 * 1024;

/// Потолок на один вход при распаковке. Выше — только явным лимитом.
const MAX_INPUT_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Подпись контейнера Unity, если она есть в начале файла.
pub fn signature(head: &[u8]) -> Option<&'static str> {
    SIGNATURES
        .iter()
        .copied()
        .find(|signature| head.starts_with(signature.as_bytes()))
}

/// Расширение из списка Unity.
pub fn has_unity_extension(path: &Path) -> bool {
    extension(path).is_some_and(|ext| UNITY_EXTS.contains(&ext.as_str()))
}

/// Файл или папка, с которыми умеет работать этот модуль.
///
/// Папка — это `*_Data` сборки, внутри которой лежит `data.unity3d`.
pub fn handles(path: &Path) -> bool {
    if path.is_dir() {
        return data_bundle(path).is_some();
    }
    if has_unity_extension(path) {
        return true;
    }
    signature(&read_head(path, 16)).is_some()
}

/// Путь к бандлу внутри папки сборки.
pub fn data_bundle(dir: &Path) -> Option<PathBuf> {
    let candidate = dir.join(DATA_BUNDLE);
    candidate.is_file().then_some(candidate)
}

fn read_head(path: &Path, count: usize) -> Vec<u8> {
    let mut head = vec![0u8; count];
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let read = file.read(&mut head).unwrap_or(0);
    head.truncate(read);
    head
}

fn class_name(class_id: i32) -> &'static str {
    CLASS_NAMES
        .iter()
        .find(|(id, _)| *id == class_id)
        .map_or("Object", |(_, name)| name)
}

/// Имя папки результата рядом с исходником: `<Игра>-assets`.
///
/// Для папки сборки (`*_Data`) и бандла `data.unity3d` внутри неё берётся имя
/// игры: «data» слишком общее, а имя папки совпало бы с самим источником.
pub fn output_dir_name(source: &Path) -> String {
    let file_name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };

    if source.is_dir() {
        return format!("{}-assets", file_name(source));
    }

    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unity".into());

    if stem.eq_ignore_ascii_case("data")
        && let Some(parent) = source.parent().map(file_name)
        && parent.to_ascii_lowercase().ends_with("_data")
    {
        return format!("{}-assets", &parent[..parent.len() - "_data".len()]);
    }

    format!("{stem}-assets")
}

/// Обзор содержимого для панели превью.
pub fn list(path: &Path) -> Result<ArchiveData, String> {
    let bundle = if path.is_dir() {
        data_bundle(path).ok_or_else(|| "в папке нет data.unity3d".to_string())?
    } else {
        path.to_path_buf()
    };

    let head = read_head(&bundle, 16);
    match signature(&head) {
        Some(signature) => list_bundle(&bundle, signature),
        // Голый serialized-файл (`resources.assets`, `level0`): считаем
        // объекты по классам — так видно, что внутри, без экспорта.
        None => list_serialized(&bundle),
    }
}

fn list_bundle(path: &Path, signature: &str) -> Result<ArchiveData, String> {
    if signature != "UnityFS" {
        return Err(format!(
            "устаревший контейнер Unity ({signature}); поддерживается только UnityFS"
        ));
    }
    let region = Region::from_file(path).map_err(|error| error.to_string())?;
    let bundle = UnityFsBundle::open_with_options(&region, BundleOpenOptions::default())
        .map_err(|error| error.to_string())?;

    let total = bundle.entries.len();
    let entries: Vec<ArchiveEntry> = bundle
        .entries
        .iter()
        .take(MAX_ARCHIVE_ENTRIES)
        .map(|entry| ArchiveEntry {
            name: entry.path.clone(),
            size: entry.size,
            is_dir: false,
        })
        .collect();

    Ok(ArchiveData {
        format: format!(
            "Unity3D · {} · Unity {}",
            bundle.header.common.signature, bundle.header.common.unity_revision
        ),
        entries,
        truncated: total > MAX_ARCHIVE_ENTRIES,
        total,
    })
}

fn list_serialized(path: &Path) -> Result<ArchiveData, String> {
    let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    if size > MAX_PREVIEW_INPUT {
        return Err(format!(
            "файл слишком велик для обзора ({size} байт); распакуйте его целиком"
        ));
    }

    let studio = open_studio(path, MAX_PREVIEW_INPUT)?;
    let mut groups: BTreeMap<i32, (usize, u64)> = BTreeMap::new();
    for object in studio.objects() {
        let slot = groups.entry(object.class_id()).or_insert((0, 0));
        slot.0 += 1;
        slot.1 += object.byte_size();
    }

    let entries: Vec<ArchiveEntry> = groups
        .into_iter()
        .map(|(class_id, (count, bytes))| ArchiveEntry {
            name: format!("{} × {count}", class_name(class_id)),
            size: bytes,
            is_dir: false,
        })
        .collect();

    Ok(ArchiveData {
        format: "Unity3D · serialized".into(),
        total: entries.len(),
        entries,
        truncated: false,
    })
}

/// Вход для `Studio`: если передан сам `data.unity3d`, читаем папку сборки.
///
/// Потоковые ресурсы (`resources.resource`, `.resS`) лежат рядом с бандлом,
/// и при открытии одного файла они теряются: пропадает звук и часть текстур.
fn collection_input(path: &Path) -> PathBuf {
    let is_data_bundle = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(DATA_BUNDLE));
    if is_data_bundle
        && path.is_file()
        && let Some(parent) = path.parent()
    {
        return parent.to_path_buf();
    }
    path.to_path_buf()
}

pub fn open_studio(path: &Path, limit: u64) -> Result<Studio, String> {
    let limits = AssetLoadLimits {
        maximum_single_entry_bytes: limit.min(MAX_INPUT_BYTES),
        maximum_expanded_bytes: limit,
        ..AssetLoadLimits::default()
    };
    let options = AssetLoadOptions {
        limits,
        ..AssetLoadOptions::default()
    };
    Studio::open_with_options(collection_input(path), options).map_err(|error| error.to_string())
}

/// Распаковка ресурсов: PNG (Texture2D, Sprite), WAV, текст, шрифты, меши.
///
/// Возвращает число записанных файлов. Сырые дампы объектов (`payload_kind`
/// `raw`), которые экспортёр делает для нераспознанных классов, удаляются:
/// для просмотра они бесполезны и составляют большую часть мусора.
pub fn extract(
    path: &Path,
    dest: &Path,
    limit: u64,
    progress: &mut impl FnMut(ExtractProgress),
) -> Result<usize, String> {
    progress(ExtractProgress {
        done_bytes: 0,
        total_bytes: 0,
        done_files: 0,
        total_files: 0,
    });

    let studio = open_studio(path, limit)?;
    let options = ExportOptions {
        maximum_total_output_bytes: limit,
        ..ExportOptions::default()
    };
    let report = studio
        .export(dest, options)
        .map_err(|error| error.to_string())?;

    let mut files = 0usize;
    for record in &report.exported {
        if record.payload_kind == "raw" {
            let _ = std::fs::remove_file(&record.output_path);
            continue;
        }
        files += 1;
    }

    if files == 0 {
        let reason = report
            .failures
            .first()
            .or(report.unsupported.first())
            .map(|failure| failure.error.clone())
            .unwrap_or_else(|| "объекты не распознаны".into());
        return Err(format!("не удалось извлечь ни одного ресурса: {reason}"));
    }

    progress(ExtractProgress {
        done_bytes: 0,
        total_bytes: 0,
        done_files: files,
        total_files: files,
    });
    Ok(files)
}
/// Идентификаторы классов Unity → имена (значения из UnityPy,
/// `ClassIDType`). Нужны только для подписи строк в превью.
const CLASS_NAMES: &[(i32, &str)] = &[
    (-1, "UnknownType"),
    (0, "Object"),
    (1, "GameObject"),
    (2, "Component"),
    (3, "LevelGameManager"),
    (4, "Transform"),
    (5, "TimeManager"),
    (6, "GlobalGameManager"),
    (8, "Behaviour"),
    (9, "GameManager"),
    (11, "AudioManager"),
    (12, "ParticleAnimator"),
    (13, "InputManager"),
    (15, "EllipsoidParticleEmitter"),
    (17, "Pipeline"),
    (18, "EditorExtension"),
    (19, "Physics2DSettings"),
    (20, "Camera"),
    (21, "Material"),
    (23, "MeshRenderer"),
    (25, "Renderer"),
    (26, "ParticleRenderer"),
    (27, "Texture"),
    (28, "Texture2D"),
    (29, "OcclusionCullingSettings"),
    (30, "GraphicsSettings"),
    (33, "MeshFilter"),
    (41, "OcclusionPortal"),
    (43, "Mesh"),
    (45, "Skybox"),
    (47, "QualitySettings"),
    (48, "Shader"),
    (49, "TextAsset"),
    (50, "Rigidbody2D"),
    (51, "Physics2DManager"),
    (53, "Collider2D"),
    (54, "Rigidbody"),
    (55, "PhysicsManager"),
    (56, "Collider"),
    (57, "Joint"),
    (58, "CircleCollider2D"),
    (59, "HingeJoint"),
    (60, "PolygonCollider2D"),
    (61, "BoxCollider2D"),
    (62, "PhysicsMaterial2D"),
    (64, "MeshCollider"),
    (65, "BoxCollider"),
    (66, "CompositeCollider2D"),
    (68, "EdgeCollider2D"),
    (70, "CapsuleCollider2D"),
    (72, "ComputeShader"),
    (74, "AnimationClip"),
    (75, "ConstantForce"),
    (76, "WorldParticleCollider"),
    (78, "TagManager"),
    (81, "AudioListener"),
    (82, "AudioSource"),
    (83, "AudioClip"),
    (84, "RenderTexture"),
    (86, "CustomRenderTexture"),
    (87, "MeshParticleEmitter"),
    (88, "ParticleEmitter"),
    (89, "Cubemap"),
    (90, "Avatar"),
    (91, "AnimatorController"),
    (92, "GUILayer"),
    (93, "RuntimeAnimatorController"),
    (94, "ScriptMapper"),
    (95, "Animator"),
    (96, "TrailRenderer"),
    (98, "DelayedCallManager"),
    (102, "TextMesh"),
    (104, "RenderSettings"),
    (108, "Light"),
    (109, "CGProgram"),
    (110, "BaseAnimationTrack"),
    (111, "Animation"),
    (114, "MonoBehaviour"),
    (115, "MonoScript"),
    (116, "MonoManager"),
    (117, "Texture3D"),
    (118, "NewAnimationTrack"),
    (119, "Projector"),
    (120, "LineRenderer"),
    (121, "Flare"),
    (122, "Halo"),
    (123, "LensFlare"),
    (124, "FlareLayer"),
    (125, "HaloLayer"),
    (126, "NavMeshProjectSettings"),
    (127, "HaloManager"),
    (128, "Font"),
    (129, "PlayerSettings"),
    (130, "NamedObject"),
    (131, "GUITexture"),
    (132, "GUIText"),
    (133, "GUIElement"),
    (134, "PhysicMaterial"),
    (135, "SphereCollider"),
    (136, "CapsuleCollider"),
    (137, "SkinnedMeshRenderer"),
    (138, "FixedJoint"),
    (140, "RaycastCollider"),
    (141, "BuildSettings"),
    (142, "AssetBundle"),
    (143, "CharacterController"),
    (144, "CharacterJoint"),
    (145, "SpringJoint"),
    (146, "WheelCollider"),
    (147, "ResourceManager"),
    (148, "NetworkView"),
    (149, "NetworkManager"),
    (150, "PreloadData"),
    (152, "MovieTexture"),
    (153, "ConfigurableJoint"),
    (154, "TerrainCollider"),
    (155, "MasterServerInterface"),
    (156, "TerrainData"),
    (157, "LightmapSettings"),
    (158, "WebCamTexture"),
    (159, "EditorSettings"),
    (160, "InteractiveCloth"),
    (161, "ClothRenderer"),
    (162, "EditorUserSettings"),
    (163, "SkinnedCloth"),
    (164, "AudioReverbFilter"),
    (165, "AudioHighPassFilter"),
    (166, "AudioChorusFilter"),
    (167, "AudioReverbZone"),
    (168, "AudioEchoFilter"),
    (169, "AudioLowPassFilter"),
    (170, "AudioDistortionFilter"),
    (171, "SparseTexture"),
    (180, "AudioBehaviour"),
    (181, "AudioFilter"),
    (182, "WindZone"),
    (183, "Cloth"),
    (184, "SubstanceArchive"),
    (185, "ProceduralMaterial"),
    (186, "ProceduralTexture"),
    (187, "Texture2DArray"),
    (188, "CubemapArray"),
    (191, "OffMeshLink"),
    (192, "OcclusionArea"),
    (193, "Tree"),
    (194, "NavMeshObsolete"),
    (195, "NavMeshAgent"),
    (196, "NavMeshSettings"),
    (197, "LightProbesLegacy"),
    (198, "ParticleSystem"),
    (199, "ParticleSystemRenderer"),
    (200, "ShaderVariantCollection"),
    (205, "LODGroup"),
    (206, "BlendTree"),
    (207, "Motion"),
    (208, "NavMeshObstacle"),
    (210, "SortingGroup"),
    (212, "SpriteRenderer"),
    (213, "Sprite"),
    (214, "CachedSpriteAtlas"),
    (215, "ReflectionProbe"),
    (216, "ReflectionProbes"),
    (218, "Terrain"),
    (220, "LightProbeGroup"),
    (221, "AnimatorOverrideController"),
    (222, "CanvasRenderer"),
    (223, "Canvas"),
    (224, "RectTransform"),
    (225, "CanvasGroup"),
    (226, "BillboardAsset"),
    (227, "BillboardRenderer"),
    (228, "SpeedTreeWindAsset"),
    (229, "AnchoredJoint2D"),
    (230, "Joint2D"),
    (231, "SpringJoint2D"),
    (232, "DistanceJoint2D"),
    (233, "HingeJoint2D"),
    (234, "SliderJoint2D"),
    (235, "WheelJoint2D"),
    (236, "ClusterInputManager"),
    (237, "BaseVideoTexture"),
    (238, "NavMeshData"),
    (240, "AudioMixer"),
    (241, "AudioMixerController"),
    (243, "AudioMixerGroupController"),
    (244, "AudioMixerEffectController"),
    (245, "AudioMixerSnapshotController"),
    (246, "PhysicsUpdateBehaviour2D"),
    (247, "ConstantForce2D"),
    (248, "Effector2D"),
    (249, "AreaEffector2D"),
    (250, "PointEffector2D"),
    (300, "RuntimeInitializeOnLoadManager"),
    (310, "UnityConnectSettings"),
    (319, "AvatarMask"),
    (320, "PlayableDirector"),
    (328, "VideoPlayer"),
    (329, "VideoClip"),
    (331, "SpriteMask"),
    (362, "WorldAnchor"),
    (363, "OcclusionCullingData"),
    (1001, "PrefabInstance"),
    (1032, "SceneAsset"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_magic_is_recognised() {
        assert_eq!(signature(b"UnityFS\0\x00\x00\x00\x08"), Some("UnityFS"));
        assert_eq!(signature(b"UnityWeb\0"), Some("UnityWeb"));
        assert_eq!(signature(b"PK\x03\x04"), None);
    }

    #[test]
    fn unity_extensions_are_recognised() {
        for name in [
            "data.unity3d",
            "bundle.unityweb",
            "resources.assets",
            "level0.bundle",
        ] {
            assert!(handles(Path::new(name)), "{name} должен считаться Unity");
        }
        assert!(!handles(Path::new("archive.zip")));
        // Потоковые стримы и .unitypackage — не «ресурсы Unity» для просмотра.
        assert!(!handles(Path::new("resources.assets.resS")));
        assert!(!handles(Path::new("assets.unitypackage")));
    }

    #[test]
    fn magic_is_detected_without_extension() {
        let dir = tempfile::tempdir().expect("временная папка");
        let path = dir.path().join("custom.bin");
        std::fs::write(&path, b"UnityFS\0\x00\x00\x00\x08rest").expect("запись");
        assert!(handles(&path));
    }

    #[test]
    fn data_dir_needs_data_bundle() {
        let dir = tempfile::tempdir().expect("временная папка");
        assert!(!handles(dir.path()));
        assert_eq!(data_bundle(dir.path()), None);

        std::fs::write(dir.path().join(DATA_BUNDLE), b"UnityFS").expect("запись");
        assert!(handles(dir.path()));
        assert_eq!(data_bundle(dir.path()), Some(dir.path().join(DATA_BUNDLE)));
    }

    #[test]
    fn broken_bundle_reports_error() {
        let dir = tempfile::tempdir().expect("временная папка");
        let path = dir.path().join("data.unity3d");
        std::fs::write(&path, b"UnityFS").expect("запись");
        assert!(list(&path).is_err());
    }

    #[test]
    fn output_dir_is_named_after_the_game() {
        assert_eq!(
            output_dir_name(Path::new("/games/Corruption Quest_Data/data.unity3d")),
            "Corruption Quest-assets"
        );
        assert_eq!(
            output_dir_name(Path::new("/games/Corruption Quest_Data")),
            "Corruption Quest_Data-assets"
        );
        assert_eq!(
            output_dir_name(Path::new("/games/bundle.unity3d")),
            "bundle-assets"
        );
        assert_eq!(
            output_dir_name(Path::new("/games/resources.assets")),
            "resources-assets"
        );
    }

    #[test]
    fn data_bundle_input_is_switched_to_its_folder() {
        let dir = tempfile::tempdir().expect("временная папка");
        let bundle = dir.path().join(DATA_BUNDLE);
        std::fs::write(&bundle, b"UnityFS").expect("запись");
        std::fs::write(dir.path().join("resources.resource"), b"data").expect("запись");

        assert_eq!(collection_input(&bundle), dir.path());
        // Обычный бандл остаётся файлом: рядом нет папки сборки.
        assert_eq!(
            collection_input(&dir.path().join("level.unity3d")),
            dir.path().join("level.unity3d")
        );
    }

    #[test]
    fn class_names_cover_common_assets() {
        assert_eq!(class_name(28), "Texture2D");
        assert_eq!(class_name(213), "Sprite");
        assert_eq!(class_name(83), "AudioClip");
        assert_eq!(class_name(999_999), "Object");
    }
}
