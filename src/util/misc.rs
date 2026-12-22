use crate::args::ARGS;
use linkify::{LinkFinder, LinkKind};
use magic_crypt::{new_magic_crypt, MagicCryptTrait};
use qrcode_generator::QrCodeEcc;
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::path::Path;

use std::time::{SystemTime, UNIX_EPOCH};

use crate::Pasta;
use crate::pasta::{attachment_dir_names, remove_attachment_dirs};

use super::db::delete_many;

pub fn remove_expired(pastas: &mut Vec<Pasta>) {
    // get current time - this will be needed to check which pastas have expired
    let timenow: i64 = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(n) => n.as_secs(),
        Err(_) => {
            log::error!("SystemTime before UNIX EPOCH!");
            0
        }
    } as i64;

    let mut expired_ids = Vec::new();

    pastas.retain(|p| {
        // keep if:
        //  expiration is `never` or not reached
        //  AND
        //  read count is less than burn limit, or no limit set
        //  AND
        //  has been read in the last N days where N is the arg --gc-days OR N is 0 (no GC)
        if (p.expiration == 0 || p.expiration > timenow)
            && (p.read_count < p.burn_after_reads || p.burn_after_reads == 0)
            && (p.last_read_days_ago() < ARGS.gc_days || ARGS.gc_days == 0)
        {
            // keep
            true
        } else {
            expired_ids.push(p.id);
            false
        }
    });

    if !expired_ids.is_empty() {
        delete_many(Some(&*pastas), &expired_ids);

        for id in expired_ids {
            remove_attachment_dirs(id);
        }
    }

    // Find and remove and attachment folders that 
    // don't actually have an upload in the database pointing
    // at them. Could be a result of an interrupted upload for example.

    // 所有仍指向数据库记录的上传目录都保留，包括数字目录、动物名目录和
    // hashid 目录，以免切换 --hash-ids 后误删旧附件。
    let mut valid_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for pasta in pastas.iter() {
        valid_ids.extend(attachment_dir_names(pasta.id));
    }

    let attachments_path = format!("{}/attachments", ARGS.data_dir);
    
    if let Ok(entries) = fs::read_dir(&attachments_path) {
        for entry in entries.flatten() {
            if let Ok(file_type) = entry.file_type() {
                if file_type.is_dir() {
                    if let Some(dir_name) = entry.file_name().to_str() {
                        if dir_name.starts_with('.') {
                            continue;
                        }
                        // Found an orphaned upload folder
                        if !valid_ids.contains(dir_name) {
                            log::info!("Removing orphaned upload directory: {}", dir_name);
                            if let Err(e) = fs::remove_dir_all(entry.path()) {
                                log::error!("Failed to remove orphaned upload {}: {}", dir_name, e);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub fn string_to_qr_svg(str: &str) -> String {
    qrcode_generator::to_svg_to_string(str, QrCodeEcc::Low, 256, None::<&str>).unwrap()
}

pub fn is_valid_url(url: &str) -> bool {
    let finder = LinkFinder::new();
    let spans: Vec<_> = finder.spans(url).collect();
    let Some(first) = spans.first() else {
        return false;
    };
    first.as_str() == url && Some(&LinkKind::Url) == first.kind()
}

pub fn encrypt(text_str: &str, key_str: &str) -> String {
    if text_str.is_empty() {
        return String::from("");
    }

    let mc = new_magic_crypt!(key_str, 256);

    mc.encrypt_str_to_base64(text_str)
}

pub fn decrypt(text_str: &str, key_str: &str) -> Result<String, magic_crypt::MagicCryptError> {
    if text_str.is_empty() {
        return Ok(String::from(""));
    }

    let mc = new_magic_crypt!(key_str, 256);

    mc.decrypt_base64_to_string(text_str)
}

pub fn encrypt_file(
    passphrase: &str,
    input_file_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Read the input file into memory
    let file = File::open(input_file_path)?;
    let mut reader = BufReader::new(file);
    let mut input_data = Vec::new();
    reader.read_to_end(&mut input_data)?;

    // Create a MagicCrypt instance with the given passphrase
    let mc = new_magic_crypt!(passphrase, 256);

    // Encrypt the input data
    let ciphertext = mc.encrypt_bytes_to_bytes(&input_data[..]);

    // Write the encrypted data to a new file with the .enc extension
    let mut f = File::create(format!("{}.enc", input_file_path))?;
    f.write_all(ciphertext.as_slice())?;
    f.sync_all()?;
    drop(f);

    // Delete the original input file
    // input_file.seek(SeekFrom::Start(0))?;
    fs::remove_file(input_file_path)?;

    Ok(())
}

/// 把明文文件加密到一个临时文件里，供上传流程最后原子地移入附件目录。
pub fn encrypt_file_to_temp(
    passphrase: &str,
    input_path: &Path,
    temp_dir: &Path,
) -> std::io::Result<tempfile::NamedTempFile> {
    let mut reader = BufReader::new(File::open(input_path)?);
    let mut input_data = Vec::new();
    reader.read_to_end(&mut input_data)?;

    let mc = new_magic_crypt!(passphrase, 256);
    let ciphertext = mc.encrypt_bytes_to_bytes(&input_data[..]);

    let mut temp = tempfile::NamedTempFile::new_in(temp_dir)?;
    temp.write_all(ciphertext.as_slice())?;
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

pub fn decrypt_file(
    passphrase: &str,
    input_file: &File,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    // Read the input file into memory
    let mut reader = BufReader::new(input_file);
    let mut ciphertext = Vec::new();
    reader.read_to_end(&mut ciphertext)?;

    // Create a MagicCrypt instance with the given passphrase
    let mc = new_magic_crypt!(passphrase, 256);
    // Encrypt the input data
    let res = mc.decrypt_bytes_to_bytes(&ciphertext[..]);

    if res.is_err() {
        return Err("Failed to decrypt file".into());
    }

    Ok(res.unwrap())
}
