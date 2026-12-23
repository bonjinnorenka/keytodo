//! Object Keyの組み立てと解釈。
//!
//! `<root>/v1/<status>/<id>.<rev>.<nonce>.<size>.<due>.<name>.<category>.<tags>`
//!
//! ファイル名の上限が255 bytesのストレージでも保存できるよう、`<id>` 以降は255 bytesごとに
//! `/` で区切る。末尾の項目は空にならないため、`.` や `..` だけの区画はできない。

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use crate::{Due, Error, Result, Status, Task, TaskId};

/// S3のObject Keyの上限。
pub const MAX_KEY_BYTES: usize = 1024;
/// TaskNameの上限(エンコード前のUTF-8)。
pub const MAX_NAME_BYTES: usize = 100;

/// `/` で区切られた1区画の上限。
const MAX_SEGMENT_BYTES: usize = 255;

const UNSET: &str = "~";
const TAG_SEPARATOR: &str = "~";

/// 1回の書き込みを表す版。同じキーに二度書き込まないことで、確認済みの古いキーを
/// 削除しても、他の端末が書いた新しいデータを消さないようにする。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Version {
    /// 書き込み時に確認できた最大の版より1大きい。
    pub rev: u32,
    /// 同じrevの同時書き込みを別のキーにする。
    pub nonce: u64,
    /// 本文のbyte数。LISTのSizeと異なるオブジェクトは、書き込みが不完全とみなす。
    pub size: u32,
}

#[derive(Debug, Clone)]
pub(crate) struct KeySpace {
    /// `<root>/v1/`
    base: String,
}

impl KeySpace {
    pub fn new(root_prefix: &str) -> Result<Self> {
        let root = root_prefix.trim_matches('/');
        // "." や ".." はURLの正規化で別のキーになるため許可しない。
        if !root.is_empty()
            && root.split('/').any(|segment| {
                matches!(segment, "" | "." | "..") || segment.len() > MAX_SEGMENT_BYTES
            })
            || root.chars().any(char::is_control)
        {
            return Err(Error::Config(format!(
                "invalid root prefix: {root_prefix:?}"
            )));
        }
        Ok(Self {
            base: if root.is_empty() {
                "v1/".into()
            } else {
                format!("{root}/v1/")
            },
        })
    }

    pub fn status_prefix(&self, status: Status) -> String {
        format!("{}{}/", self.base, status.as_str())
    }

    pub fn task_prefix(&self, status: Status, id: TaskId) -> String {
        format!("{}{id}.", self.status_prefix(status))
    }

    /// 値を検証せずにキーを組み立てる。書き込みには `validated_key` を使うこと。
    fn key(&self, task: &Task, version: Version) -> String {
        let tags = if task.tags.is_empty() {
            UNSET.into()
        } else {
            task.tags
                .iter()
                .map(|tag| encode(tag))
                .collect::<Vec<_>>()
                .join(TAG_SEPARATOR)
        };
        // 更新を重ねても長さが変わらないよう、版は固定長にする。
        let fields = format!(
            "{}.{:08x}.{:016x}.{:08x}.{}.{}.{}.{tags}",
            task.id,
            version.rev,
            version.nonce,
            version.size,
            task.due.map_or(UNSET.into(), Due::to_key),
            encode(&task.name),
            task.category.as_deref().map_or(UNSET.into(), encode),
        );
        let mut key = self.status_prefix(task.status);
        for (i, segment) in fields.as_bytes().chunks(MAX_SEGMENT_BYTES).enumerate() {
            if i > 0 {
                key.push('/');
            }
            key.push_str(std::str::from_utf8(segment).expect("fields are ASCII"));
        }
        key
    }

    pub fn validated_key(&self, task: &Task, version: Version) -> Result<String> {
        if task.name.trim().is_empty() {
            return Err(Error::Validation("task name must not be empty".into()));
        }
        if task.name.len() > MAX_NAME_BYTES {
            return Err(Error::Validation(format!(
                "task name must be at most {MAX_NAME_BYTES} bytes in UTF-8, got {}",
                task.name.len()
            )));
        }
        if task
            .category
            .as_deref()
            .is_some_and(|c| c.trim().is_empty())
        {
            return Err(Error::Validation("category must not be empty".into()));
        }
        if task.tags.iter().any(|tag| tag.trim().is_empty()) {
            return Err(Error::Validation("tags must not be empty".into()));
        }

        let key = self.key(task, version);
        // archiveはactiveより1 byte長い。作成できたタスクが完了できなくなる事態を防ぐため、
        // 現在のStatusに関係なく長い方で検証する。
        let longest = key.len() - task.status.as_str().len() + Status::Archive.as_str().len();
        if longest > MAX_KEY_BYTES {
            return Err(Error::Validation(format!(
                "object key would be {longest} bytes (limit {MAX_KEY_BYTES}); shorten the category or tags"
            )));
        }
        Ok(key)
    }

    /// 正規の形式でないキーに対してはNoneを返す。
    pub fn parse(&self, key: &str) -> Option<(Task, Version)> {
        let (status, rest) = key.strip_prefix(&self.base)?.split_once('/')?;
        let status = match status {
            "active" => Status::Active,
            "archive" => Status::Archive,
            _ => return None,
        };
        let rest = rest.replace('/', "");
        let fields: Vec<&str> = rest.split('.').collect();
        let [id, rev, nonce, size, due, name, category, tags] = fields[..] else {
            return None;
        };
        let version = Version {
            rev: u32::from_str_radix(rev, 16).ok()?,
            nonce: u64::from_str_radix(nonce, 16).ok()?,
            size: u32::from_str_radix(size, 16).ok()?,
        };
        let task = Task {
            id: id.parse().ok()?,
            name: decode(name)?,
            status,
            due: match due {
                UNSET => None,
                value => Some(Due::from_key(value)?),
            },
            category: match category {
                UNSET => None,
                value => Some(decode(value)?),
            },
            tags: match tags {
                UNSET => Vec::new(),
                value => value
                    .split(TAG_SEPARATOR)
                    .map(decode)
                    .collect::<Option<_>>()?,
            },
            updated_at: None,
        };
        // 再構築して一致しないキー(小文字のULIDや区切り位置の違い等)は、IDのprefixで検索できないため除外する。
        (self.key(&task, version) == key).then_some((task, version))
    }
}

fn encode(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(value)
}

fn decode(value: &str) -> Option<String> {
    let text = String::from_utf8(URL_SAFE_NO_PAD.decode(value).ok()?).ok()?;
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "01ARZ3NDEKTSV4RRFFQ69G5FAV";
    const VERSION: Version = Version {
        rev: 1,
        nonce: 0xabc,
        size: 16,
    };
    const V: &str = "00000001.0000000000000abc.00000010";

    fn task(name: &str) -> Task {
        Task {
            id: ID.parse().unwrap(),
            name: name.into(),
            status: Status::Active,
            due: None,
            category: None,
            tags: vec![],
            updated_at: None,
        }
    }

    fn keys() -> KeySpace {
        KeySpace::new("keytodo").unwrap()
    }

    #[test]
    fn minimal_and_full_keys_match_the_specification() {
        let mut t = task("a");
        assert_eq!(
            keys().validated_key(&t, VERSION).unwrap(),
            format!("keytodo/v1/active/{ID}.{V}.~.YQ.~.~")
        );
        t.status = Status::Archive;
        t.due = Due::from_key("20261224T145900Z");
        t.category = Some("b".into());
        t.tags = vec!["c".into(), "d".into()];
        assert_eq!(
            keys().validated_key(&t, VERSION).unwrap(),
            format!("keytodo/v1/archive/{ID}.{V}.20261224T145900Z.YQ.Yg.Yw~ZA")
        );
    }

    #[test]
    fn japanese_and_special_characters_round_trip() {
        let mut t = task("牛乳を買う🥛 a/b.c~d?&=%+\n");
        t.category = Some("~".into());
        t.tags = vec!["../..".into(), "日本語".into(), ">>>???".into()];
        let key = keys().validated_key(&t, VERSION).unwrap();
        assert!(
            key.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._~-".contains(&b))
        );
        assert_eq!(keys().parse(&key), Some((t, VERSION)));
    }

    #[test]
    fn name_limit_is_100_utf8_bytes() {
        assert!(
            keys()
                .validated_key(&task(&"a".repeat(100)), VERSION)
                .is_ok()
        );
        assert!(
            keys()
                .validated_key(&task(&"a".repeat(101)), VERSION)
                .is_err()
        );
        assert!(
            keys()
                .validated_key(&task(&"あ".repeat(33)), VERSION)
                .is_ok()
        );
        assert!(
            keys()
                .validated_key(&task(&"あ".repeat(34)), VERSION)
                .is_err()
        );
        assert!(keys().validated_key(&task("  "), VERSION).is_err());
    }

    #[test]
    fn an_active_task_at_the_limit_can_still_be_archived() {
        let mut accepted = None;
        for length in 1..1000 {
            let mut t = task("a");
            t.category = Some("c".repeat(length));
            match keys().validated_key(&t, VERSION) {
                Ok(_) => accepted = Some(t),
                Err(_) => break,
            }
        }
        let mut t = accepted.unwrap();
        t.status = Status::Archive;
        let length = keys().validated_key(&t, VERSION).unwrap().len();
        assert!((1022..=1024).contains(&length), "{length}");
    }

    #[test]
    fn long_keys_are_split_into_segments_that_round_trip() {
        // 区切りがどの位置に来ても解釈できること。
        for length in 1..500 {
            let mut t = task("a");
            t.tags = vec!["t".repeat(length), "x".into()];
            let key = keys().validated_key(&t, VERSION).unwrap();
            assert!(
                key.split('/')
                    .all(|s| !matches!(s, "" | "." | "..") && s.len() <= MAX_SEGMENT_BYTES),
                "{key}"
            );
            assert_eq!(keys().parse(&key), Some((t, VERSION)));
        }
    }

    #[test]
    fn malformed_keys_are_not_parsed() {
        for key in [
            "keytodo/v1/active/".to_string(),
            format!("other/v1/active/{ID}.{V}.~.YQ.~.~"),
            format!("keytodo/v1/done/{ID}.{V}.~.YQ.~.~"),
            format!("keytodo/v1/active/{}.{V}.~.YQ.~.~", ID.to_lowercase()),
            format!("keytodo/v1/active/{ID}.~.YQ.~.~"),
            format!("keytodo/v1/active/{ID}.1.abc.10.~.YQ.~.~"),
            format!("keytodo/v1/active/{ID}/.{V}.~.YQ.~.~"),
            format!("keytodo/v1/active/{ID}.{V}.~.YQ.~"),
            format!("keytodo/v1/active/{ID}.{V}.~.~.~.~"),
            format!("keytodo/v1/active/{ID}.{V}.~.YQ==.~.~"),
            format!("keytodo/v1/active/{ID}.{V}.~._w.~.~"),
            format!("keytodo/v1/active/{ID}.{V}.2026.YQ.~.~"),
        ] {
            assert_eq!(keys().parse(&key), None, "{key}");
        }
    }

    #[test]
    fn root_prefix_is_configurable() {
        for (root, expected) in [("", "v1/active/"), ("/a/b/", "a/b/v1/active/")] {
            let keys = KeySpace::new(root).unwrap();
            assert_eq!(keys.status_prefix(Status::Active), expected);
        }
        assert!(KeySpace::new("a/../b").is_err());
        assert!(KeySpace::new("a//b").is_err());
        assert!(KeySpace::new(&"a".repeat(256)).is_err());
    }
}
