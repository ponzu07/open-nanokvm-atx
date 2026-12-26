//! 利用者と機器の一覧。1つのJSONのファイルに置く。

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Write},
    net::IpAddr,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, serde::rfc3339};
use tokio::task::spawn_blocking;

use crate::input;

const FILE: &str = "kvmadmin.json";

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Data {
    pub users: BTreeMap<u32, User>,
    pub devices: BTreeMap<u32, Device>,
    /// 最後に使った番号。消した番号を使い回すと、古い画面からの操作が別の行に当たる
    last_user: u32,
    last_device: u32,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub name: String,
    /// argon2idのハッシュ
    pub password: String,
    pub phone: String,
    pub email: String,
    #[serde(with = "rfc3339")]
    pub created: OffsetDateTime,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub address: IpAddr,
    /// mDNSの名前
    pub name: String,
    pub mac: String,
    pub remark: String,
    pub source: Source,
    #[serde(with = "rfc3339::option")]
    pub last_seen: Option<OffsetDateTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Manual,
    Discovered,
}

impl Data {
    pub fn addresses(&self) -> Vec<IpAddr> {
        self.devices.values().map(|device| device.address).collect()
    }

    pub fn add_user(&mut self, user: User) -> u32 {
        self.last_user += 1;
        self.users.insert(self.last_user, user);
        self.last_user
    }

    pub fn add_device(&mut self, device: Device) -> u32 {
        self.last_device += 1;
        self.devices.insert(self.last_device, device);
        self.last_device
    }
}

pub struct Store {
    directory: PathBuf,
    data: Mutex<Arc<Data>>,
    writer: Mutex<()>,
}

impl Store {
    pub fn open(directory: PathBuf) -> Result<Self> {
        let path = directory.join(FILE);
        let mut data: Data = match fs::read(&path) {
            Ok(text) => serde_json::from_slice(&text)
                .map_err(|error| anyhow!("{}: {error}", path.display()))?,
            // 読めないだけのファイルを空とみなすと、初期のパスワードでログインできてしまう
            Err(error) if error.kind() == ErrorKind::NotFound => Data::default(),
            Err(error) => return Err(error).with_context(|| path.display().to_string()),
        };
        // 手で書き足した行の番号を使い回さず、MACアドレスは比べられる形にそろえる
        data.last_user = data
            .users
            .keys()
            .fold(data.last_user, |last, id| last.max(*id));
        data.last_device = data
            .devices
            .keys()
            .fold(data.last_device, |last, id| last.max(*id));
        for device in data.devices.values_mut() {
            device.mac = input::mac(&device.mac).unwrap_or_default();
        }
        Ok(Self {
            directory,
            data: Mutex::new(Arc::new(data)),
            writer: Mutex::default(),
        })
    }

    pub fn data(&self) -> Arc<Data> {
        lock(&self.data).clone()
    }

    /// 変更をファイルに書いてから、見えるようにする。changeの中で見た内容は、書き終わるまで変わらない。
    pub async fn update<T, E>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut Data) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<io::Error> + Send + 'static,
    {
        let store = self.clone();
        spawn_blocking(move || {
            let _turn = lock(&store.writer);
            let old = store.data();
            let mut data = Data::clone(&old);
            let result = change(&mut data)?;
            if data != *old {
                store.write(&data)?;
                *lock(&store.data) = Arc::new(data);
            }
            Ok(result)
        })
        .await
        .map_err(io::Error::from)?
    }

    /// 書いている途中で電源が切れても、前の内容か新しい内容のどちらかが丸ごと残る。
    fn write(&self, data: &Data) -> io::Result<()> {
        let new = self.directory.join(format!("{FILE}.new"));
        let mut text = serde_json::to_vec_pretty(data)?;
        text.push(b'\n');
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&new)?;
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(new, self.directory.join(FILE))?;
        File::open(&self.directory)?.sync_all()
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub mod tests {
    use std::{
        ops::Deref,
        os::unix::fs::{MetadataExt, symlink},
        path::Path,
        process,
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::*;

    /// テストの間だけあるディレクトリー。
    pub struct Directory(PathBuf);

    impl Directory {
        pub fn new() -> Self {
            static NUMBER: AtomicU32 = AtomicU32::new(0);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("kvmadmin-{}-{number}", process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Deref for Directory {
        type Target = Path;

        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    pub fn device(address: &str) -> Device {
        Device {
            address: address.parse().unwrap(),
            name: String::new(),
            mac: String::new(),
            remark: String::new(),
            source: Source::Manual,
            last_seen: None,
        }
    }

    fn open(directory: &Directory) -> Arc<Store> {
        Arc::new(Store::open(directory.to_path_buf()).unwrap())
    }

    async fn add(store: &Arc<Store>, address: &str) -> io::Result<u32> {
        let device = device(address);
        store.update(move |data| Ok(data.add_device(device))).await
    }

    #[tokio::test]
    async fn keeps_changes_after_a_restart() {
        let directory = Directory::new();
        let store = open(&directory);
        assert_eq!(add(&store, "192.0.2.1").await.unwrap(), 1);
        assert_eq!(add(&store, "2001:db8::1").await.unwrap(), 2);
        let seen = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let change = move |data: &mut Data| {
            data.devices.get_mut(&2).unwrap().last_seen = Some(seen);
            data.devices.remove(&1);
            Ok::<_, io::Error>(())
        };
        store.update(change).await.unwrap();

        let text = fs::read_to_string(directory.join(FILE)).unwrap();
        assert!(
            text.contains("\n      \"last_seen\": \"2027-01-15T08:00:00Z\"\n"),
            "{text}"
        );
        assert_eq!(
            fs::metadata(directory.join(FILE)).unwrap().mode() & 0o777,
            0o600
        );

        let store = open(&directory);
        assert_eq!(
            store.data().addresses(),
            ["2001:db8::1".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(store.data().devices[&2].last_seen, Some(seen));
        // 消した番号は使い回さない
        assert_eq!(add(&store, "192.0.2.1").await.unwrap(), 3);
    }

    #[tokio::test]
    async fn keeps_rows_written_by_hand() {
        let directory = Directory::new();
        add(&open(&directory), "192.0.2.1").await.unwrap();
        let path = directory.join(FILE);
        let mut file: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        file["devices"]["7"] = file["devices"]["1"].clone();
        file["devices"]["7"]["mac"] = "02-00-5E-00-53-01".into();
        fs::write(&path, file.to_string()).unwrap();

        let store = open(&directory);
        assert_eq!(store.data().devices[&7].mac, "02:00:5e:00:53:01");
        assert_eq!(add(&store, "192.0.2.2").await.unwrap(), 8);
    }

    #[tokio::test]
    async fn survives_a_power_cut_while_writing() {
        let directory = Directory::new();
        add(&open(&directory), "192.0.2.1").await.unwrap();
        let text = fs::read(directory.join(FILE)).unwrap();
        // 名前を変える前に切れると、途中までの新しいファイルが残る
        for length in [0, 1, text.len() / 2, text.len()] {
            fs::write(directory.join(format!("{FILE}.new")), &text[..length]).unwrap();
            let store = open(&directory);
            assert_eq!(store.data().devices.len(), 1);
            add(&store, "192.0.2.2").await.unwrap();
            assert_eq!(open(&directory).data().devices.len(), 2);
            fs::write(directory.join(FILE), &text).unwrap();
        }
    }

    #[test]
    fn refuses_a_broken_file() {
        let directory = Directory::new();
        for text in ["", "{", "{}", "[]", "\0\0\0\0"] {
            fs::write(directory.join(FILE), text).unwrap();
            let error = Store::open(directory.to_path_buf())
                .err()
                .unwrap()
                .to_string();
            assert!(error.contains(FILE) && error.contains("line"), "{error}");
        }
        fs::remove_file(directory.join(FILE)).unwrap();
        fs::create_dir(directory.join(FILE)).unwrap();
        assert!(Store::open(directory.to_path_buf()).is_err());
    }

    #[tokio::test]
    async fn changes_nothing_when_the_disk_is_full() {
        let directory = Directory::new();
        let store = open(&directory);
        add(&store, "192.0.2.1").await.unwrap();
        symlink("/dev/full", directory.join(format!("{FILE}.new"))).unwrap();
        let error = add(&store, "192.0.2.2").await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::StorageFull);
        assert_eq!(store.data().devices.len(), 1);
        assert_eq!(open(&directory).data().devices.len(), 1);
    }

    #[tokio::test]
    async fn writes_only_changes() {
        let directory = Directory::new();
        let store = open(&directory);
        add(&store, "192.0.2.1").await.unwrap();
        let inode = || fs::metadata(directory.join(FILE)).unwrap().ino();
        let before = inode();
        store.update(|_| Ok::<_, io::Error>(())).await.unwrap();
        assert_eq!(inode(), before);
    }

    #[tokio::test]
    async fn keeps_changes_made_at_the_same_time() {
        let directory = Directory::new();
        let store = open(&directory);
        let changes: Vec<_> = (1..=20)
            .map(|number| {
                let store = store.clone();
                tokio::spawn(
                    async move { add(&store, &format!("192.0.2.{number}")).await.unwrap() },
                )
            })
            .collect();
        for change in changes {
            change.await.unwrap();
        }
        assert_eq!(open(&directory).data().devices.len(), 20);
    }
}
