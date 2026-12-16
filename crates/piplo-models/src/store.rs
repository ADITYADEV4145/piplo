use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug)]
pub struct Artifact {
    pub name: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct Manifest {
    pub source: &'static str,
    pub revision: &'static str,
    pub license: &'static str,
    pub runtime: &'static str,
    pub files: &'static [Artifact],
}

impl Manifest {
    pub fn download_bytes(self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }
    pub fn repair_disk_bytes(self) -> u64 {
        2 * self.download_bytes()
    }
}

pub const QWEN: Manifest = Manifest {
    source: "https://huggingface.co/Qwen/Qwen3-VL-2B-Instruct",
    revision: "89644892e4d85e24eaac8bacfd4f463576704203",
    license: "Apache-2.0",
    runtime: "Candle 0.11.1; unquantized BF16 Safetensors; CPU or Apple Metal",
    files: &[
        Artifact {
            name: "config.json",
            bytes: 1505,
            sha256: "bec4b3d446efa05807365c9e1cec03ac590836879d02f3a6da879971154bdd3b",
        },
        Artifact {
            name: "preprocessor_config.json",
            bytes: 390,
            sha256: "27225450ac9c6529872ee1924fcb0962ff5634834f817040f444118116f4e516",
        },
        Artifact {
            name: "tokenizer.json",
            bytes: 7032403,
            sha256: "a5d85b6dcc535e6b93115a9ef287e6132fdbf30270da6218194ba742261173c7",
        },
        Artifact {
            name: "model.safetensors",
            bytes: 4255140312,
            sha256: "7de1838c87a5349b016c26a1c3f7d2bc400a3d485f95ef39a7059ffd734977a0",
        },
    ],
};

pub const QWEN_TEXT: Manifest = Manifest {
    source: "https://huggingface.co/Qwen/Qwen3-0.6B",
    revision: "c1899de289a04d12100db370d81485cdf75e47ca",
    license: "Apache-2.0",
    runtime: "Candle 0.11.1; unquantized BF16 weights; F32 CPU or BF16 Apple Metal",
    files: &[
        Artifact {
            name: "config.json",
            bytes: 726,
            sha256: "660db3b73d788119c04535e48cf9be5f55bc3100841a718637ae695b442f27dd",
        },
        Artifact {
            name: "tokenizer.json",
            bytes: 11422654,
            sha256: "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
        },
        Artifact {
            name: "model.safetensors",
            bytes: 1503300328,
            sha256: "f47f71177f32bcd101b7573ec9171e6a57f4f4d31148d38e382306f42996874b",
        },
    ],
};

pub const QWEN_4B: Manifest = Manifest {
    source: "https://huggingface.co/Qwen/Qwen3-4B-GGUF",
    revision: "bc640142c66e1fdd12af0bd68f40445458f3869b",
    license: "Apache-2.0",
    runtime: "Candle 0.11.1; Q4_K_M GGUF CPU",
    files: &[
        Artifact {
            name: "Qwen3-4B-Q4_K_M.gguf",
            bytes: 2497280256,
            sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        },
        Artifact {
            name: "tokenizer.json",
            bytes: 11422654,
            sha256: "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
        },
    ],
};

pub struct Store<'a> {
    root: &'a Path,
    manifest: Manifest,
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

impl<'a> Store<'a> {
    pub fn new(root: &'a Path, manifest: Manifest) -> Self {
        Self { root, manifest }
    }

    pub fn active(&self) -> io::Result<PathBuf> {
        let pointer = self.root.join("active");
        if !fs::symlink_metadata(&pointer)?.is_file() {
            return Err(io::Error::other("invalid active model pointer"));
        }
        let mut generation = String::new();
        File::open(pointer)?
            .take(64)
            .read_to_string(&mut generation)?;
        if !generation_name(&generation) {
            return Err(io::Error::other("invalid active model generation"));
        }
        let dir = self.root.join(generation);
        if !fs::symlink_metadata(&dir)?.is_dir() {
            return Err(io::Error::other(
                "active model directory is not a directory",
            ));
        }
        for &artifact in self.manifest.files {
            verify(&dir.join(artifact.name), artifact)?;
        }
        Ok(dir)
    }

    pub fn import(
        &self,
        source: &Path,
        progress: impl FnMut(&'static str, u64, u64),
    ) -> io::Result<PathBuf> {
        self.install(
            |artifact, _| {
                let source = source.join(artifact.name);
                if !fs::symlink_metadata(&source)?.is_file() {
                    return Err(io::Error::other("local import requires regular files"));
                }
                let file = File::open(source)?;
                if file.metadata()?.len() != artifact.bytes {
                    return Err(io::Error::other(
                        "local file size does not match the manifest",
                    ));
                }
                Ok((0, file))
            },
            progress,
        )
    }

    pub fn install<R: Read>(
        &self,
        mut fetch: impl FnMut(Artifact, u64) -> io::Result<(u64, R)>,
        mut progress: impl FnMut(&'static str, u64, u64),
    ) -> io::Result<PathBuf> {
        let _lock = self.lock()?;
        let staging = self.root.join("partial");
        fs::create_dir_all(&staging)?;
        if !fs::symlink_metadata(&staging)?.is_dir() {
            return Err(io::Error::other("invalid staging directory"));
        }
        for &artifact in self.manifest.files {
            let path = staging.join(artifact.name);
            let offset = match fs::symlink_metadata(&path) {
                Ok(m) if m.is_file() && m.len() < artifact.bytes => m.len(),
                Ok(m) if m.is_file() => {
                    if verify(&path, artifact).is_ok() {
                        progress(artifact.name, artifact.bytes, artifact.bytes);
                        continue;
                    }
                    fs::remove_file(&path)?;
                    0
                }
                Ok(_) => return Err(io::Error::other("invalid partial file")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                Err(e) => return Err(e),
            };
            let (start, mut input) = fetch(artifact, offset)?;
            if start != 0 && start != offset {
                return Err(io::Error::other("invalid resume offset"));
            }
            let mut output = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(start == 0)
                .append(start != 0)
                .open(&path)?;
            let mut count = start;
            let mut buffer = vec![0; 256 * 1024];
            while count < artifact.bytes {
                let cap = buffer.len().min((artifact.bytes - count) as usize);
                let n = input.read(&mut buffer[..cap])?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "partial model retained for resume",
                    ));
                }
                output.write_all(&buffer[..n])?;
                count += n as u64;
                progress(artifact.name, count, artifact.bytes);
            }
            if input.read(&mut [0])? != 0 || verify(&path, artifact).is_err() {
                drop(output);
                fs::remove_file(&path)?;
                return Err(io::Error::other(
                    "download does not match model manifest; repair may retry",
                ));
            }
            output.sync_all()?;
        }
        let generation = format!(
            "model-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_nanos()
        );
        let active_dir = self.root.join(&generation);
        fs::rename(&staging, &active_dir)?;
        let pointer = self.root.join("next-active");
        match fs::remove_file(&pointer) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut next = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&pointer)?;
        next.write_all(generation.as_bytes())?;
        next.sync_all()?;
        fs::rename(pointer, self.root.join("active"))?;
        File::open(self.root)?.sync_all()?;
        self.prune(Some(&generation))?;
        Ok(active_dir)
    }

    pub fn remove(&self) -> io::Result<()> {
        let _lock = self.lock()?;
        match fs::remove_file(self.root.join("active")) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.prune(None)?;
        let partial = self.root.join("partial");
        if partial.is_dir() {
            fs::remove_dir_all(partial)?;
        }
        Ok(())
    }

    fn lock(&self) -> io::Result<Lock> {
        fs::create_dir_all(self.root)?;
        let lock = self.root.join(".installing");
        fs::create_dir(&lock)?;
        Ok(Lock(lock))
    }

    fn prune(&self, keep: Option<&str>) -> io::Result<()> {
        for entry in fs::read_dir(self.root)? {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str()
                && generation_name(name)
                && Some(name) != keep
                && entry.file_type()?.is_dir()
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
        Ok(())
    }
}

fn generation_name(name: &str) -> bool {
    name.strip_prefix("model-").is_some_and(|digits| {
        !digits.is_empty() && digits.len() <= 30 && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn verify(path: &Path, artifact: Artifact) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.len() != artifact.bytes {
        return Err(io::Error::other(
            "model file type or size does not match manifest",
        ));
    }
    let file = File::open(path)?;
    let mut sha = Sha256::new();
    let mut file = file.take(artifact.bytes + 1);
    let mut buffer = vec![0; 256 * 1024];
    let mut count = 0;
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
        count += n as u64;
    }
    if count != artifact.bytes || format!("{:x}", sha.finalize()) != artifact.sha256 {
        return Err(io::Error::other("model SHA-256 does not match manifest"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_verify_repair_and_remove_are_transactional() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("piplo-store-{}-{unique}", std::process::id()));
        let store = Store::new(
            &dir,
            Manifest {
                files: &[Artifact {
                    name: "weights",
                    bytes: 3,
                    sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                }],
                ..QWEN
            },
        );
        let ignored = |_, _, _| {};
        assert!(
            store
                .install(
                    |_, offset| {
                        assert_eq!(offset, 0);
                        Ok((0, &b"ab"[..]))
                    },
                    ignored
                )
                .is_err()
        );
        assert!(store.active().is_err());
        let active = store
            .install(
                |_, offset| {
                    assert_eq!(offset, 2);
                    Ok((2, &b"c"[..]))
                },
                ignored,
            )
            .unwrap();
        assert_eq!(store.active().unwrap(), active);
        assert!(store.install(|_, _| Ok((0, &b"bad"[..])), ignored).is_err());
        assert_eq!(store.active().unwrap(), active);
        fs::write(active.join("weights"), b"bad").unwrap();
        assert!(store.active().is_err());
        let repaired = store.install(|_, _| Ok((0, &b"abc"[..])), ignored).unwrap();
        assert_ne!(active, repaired);
        assert_eq!(store.active().unwrap(), repaired);
        store.remove().unwrap();
        assert!(store.active().is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
