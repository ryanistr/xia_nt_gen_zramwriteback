/*
 * ZRAM Writeback Manager & Enabler
 *
 * FLAGS:
 * -b [size_bytes] : Backing device size (e.g., 2147483648).
 * -s [size_str]   : ZRAM size (e.g., "55%" or "4096M").
 * --setup         : PERFORMS THE ACTIVATION (Replaces swapon_all).
 * --validate      : checks status (unchanged).
 */

use std::env;
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::process::{Command, Stdio};

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_print(prio: c_int, tag: *const c_char, fmt: *const c_char, ...) -> c_int;
}

#[link(name = "c")]
unsafe extern "C" {
    fn __system_property_set(key: *const c_char, value: *const c_char) -> c_int;
    fn __system_property_get(key: *const c_char, value: *mut c_char) -> c_int;
}

const LOG_TAG: &str = "Xia-RAMBoost";
const ANDROID_LOG_DEBUG: c_int = 3;
const ANDROID_LOG_ERROR: c_int = 6;

const ZRAM_DEV: &str = "/dev/block/zram0";
const BACKING_FILE_PATH: &str = "/data/vendor/zram/xram";
const ZRAM_RESET: &str = "/sys/block/zram0/reset";
const ZRAM_BACKING_DEV: &str = "/sys/block/zram0/backing_dev";
const ZRAM_DISKSIZE: &str = "/sys/block/zram0/disksize";
const PROP_DISK_INIT: &str = "persist.sys.zramwriteback_disk_init";
const PROP_LAST_SUCCESS: &str = "persist.sys.zramwriteback_last_successful_size";
const PROP_VENDOR_DEBUG: &str = "persist.vendor.rianixia.debug";
const PROP_DEBUG: &str = "persist.sys.rianixia.debug";

fn main() {
    let args: Vec<String> = env::args().collect();
    log_debug(&format!("Xia-RAMBoost invoked with: {:?}", args));

    let mut zram_size_str = String::from("75%");
    let mut backing_size_bytes: u64 = 0;
    let mut setup_mode = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-s" => {
                if i + 1 < args.len() {
                    zram_size_str = args[i + 1].clone();
                    i += 1;
                }
            }
            "-b" => {
                if i + 1 < args.len() {
                    backing_size_bytes = args[i + 1].parse().unwrap_or(0);
                    i += 1;
                }
            }
            "--setup" => {
                setup_mode = true;
            }
            _ => {}
        }
        i += 1;
    }

    if setup_mode {
        if backing_size_bytes == 0 {
            log_error("Setup failed: Backing size is 0");
            return;
        }

        match perform_manual_activation(&zram_size_str, backing_size_bytes) {
            Err(e) => {
                log_error(&format!("Activation Failed: {}", e));
                set_property(PROP_DISK_INIT, "0");
            }
            Ok(_) => {
                log_debug("Activation Success!");
                set_property(PROP_LAST_SUCCESS, &backing_size_bytes.to_string());
                set_property(PROP_DISK_INIT, "1");
            }
        }
    }
}

fn perform_manual_activation(zram_size_str: &str, backing_size_bytes: u64) -> Result<(), String> {
    log_debug("Starting Manual Activation Sequence...");

    let zram_bytes = calculate_zram_size_bytes(zram_size_str)?;
    log_debug(&format!("Target ZRAM Size: {} bytes", zram_bytes));

    prepare_backing_file(BACKING_FILE_PATH, backing_size_bytes)?;

    run_cmd("swapoff", &[ZRAM_DEV], true); 
    write_to_file(ZRAM_RESET, "1")?;
    
    let _ = run_cmd("losetup", &["-D"], true); 
    
    let loop_dev = setup_loop_device(BACKING_FILE_PATH)?;
    log_debug(&format!("Attached to loop device: {}", loop_dev));

    write_to_file(ZRAM_BACKING_DEV, &loop_dev)?;

    write_to_file(ZRAM_DISKSIZE, &zram_bytes.to_string())?;

    match run_cmd("mkswap", &[ZRAM_DEV], false) {
        Ok(_) => log_debug("mkswap successful"),
        Err(e) => return Err(format!("mkswap failed: {}", e)),
    }

    match run_cmd("swapon", &[ZRAM_DEV, "-p", "10"], false) {
        Ok(_) => log_debug("swapon successful"),
        Err(e) => return Err(format!("swapon failed: {}", e)),
    }

    Ok(())
}

fn prepare_backing_file(path: &str, size_bytes: u64) -> Result<(), String> {
    let p = Path::new(path);
    
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let file = File::create(path).map_err(|e| format!("Failed to create file: {}", e))?;
    
    file.set_len(size_bytes).map_err(|e| format!("Failed to set length: {}", e))?;
    
    log_debug(&format!("Backing file prepared: {} ({} bytes)", path, size_bytes));
    Ok(())
}

fn setup_loop_device(file_path: &str) -> Result<String, String> {
    let output = Command::new("losetup")
        .arg("-f")
        .arg("--show")
        .arg(file_path)
        .output()
        .map_err(|e| format!("Failed to exec losetup: {}", e))?;

    if !output.status.success() {
        return Err(String::from("losetup failed to attach device"));
    }

    let dev_name = String::from_utf8(output.stdout)
        .map_err(|_| "Invalid utf8 from losetup")?
        .trim()
        .to_string();

    if dev_name.is_empty() {
        return Err(String::from("losetup returned empty device name"));
    }

    Ok(dev_name)
}

fn calculate_zram_size_bytes(size_str: &str) -> Result<u64, String> {
    if size_str.ends_with("%") {
        let percent: f64 = size_str.trim_end_matches('%').parse().map_err(|_| "Invalid percentage")?;
        let mem_total_kb = get_total_ram_kb()?;
        let zram_bytes = (mem_total_kb as f64 * 1024.0 * (percent / 100.0)) as u64;
        Ok(zram_bytes)
    } else if size_str.to_uppercase().ends_with("M") {
         let mb: u64 = size_str.trim_end_matches(|c: char| !c.is_numeric()).parse().map_err(|_| "Invalid MB format")?;
         Ok(mb * 1024 * 1024)
    } else {
        size_str.parse::<u64>().map_err(|_| String::from("Invalid size format"))
    }
}

fn get_total_ram_kb() -> Result<u64, String> {
    let file = File::open("/proc/meminfo").map_err(|_| "Cannot open meminfo")?;
    let reader = BufReader::new(file);

    for line in reader.lines() {
        if let Ok(l) = line {
            if l.starts_with("MemTotal:") {
                let parts: Vec<&str> = l.split_whitespace().collect();
                if parts.len() >= 2 {
                    return parts[1].parse::<u64>().map_err(|_| String::from("Failed to parse MemTotal"));
                }
            }
        }
    }
    Err(String::from("MemTotal not found"))
}

fn run_cmd(cmd: &str, args: &[&str], ignore_error: bool) -> Result<(), String> {
    let status = Command::new(cmd)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;

    if status.success() || ignore_error {
        Ok(())
    } else {
        Err(format!("{} exited with error", cmd))
    }
}

fn write_to_file(path: &str, content: &str) -> Result<(), String> {
    let mut file = File::create(path).map_err(|e| e.to_string())?;
    file.write_all(content.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

fn debug_enabled() -> bool {
    // Vendor alias wins; an explicit 0/false on it disables debug.
    let raw = get_property(PROP_VENDOR_DEBUG);
    let raw = if raw.is_empty() {
        get_property(PROP_DEBUG)
    } else {
        raw
    };
    let raw = raw.trim();
    raw == "1" || raw.eq_ignore_ascii_case("true")
}

fn log_debug(message: &str) {
    if debug_enabled() {
        let tag = CString::new(LOG_TAG).unwrap();
        let fmt = CString::new("%s").unwrap();
        let msg = CString::new(message).unwrap();
        unsafe {
            __android_log_print(ANDROID_LOG_DEBUG, tag.as_ptr(), fmt.as_ptr(), msg.as_ptr());
        }
    }
}

fn log_error(message: &str) {
    let tag = CString::new(LOG_TAG).unwrap();
    let fmt = CString::new("%s").unwrap();
    let msg = CString::new(message).unwrap();
    unsafe {
        __android_log_print(ANDROID_LOG_ERROR, tag.as_ptr(), fmt.as_ptr(), msg.as_ptr());
    }
}

fn get_property(key: &str) -> String {
    let c_key = CString::new(key).unwrap_or_default();
    let mut buffer = vec![0u8; 128];
    unsafe {
        let len = __system_property_get(c_key.as_ptr(), buffer.as_mut_ptr() as *mut c_char);
        if len > 0 {
            if let Ok(c_str) = std::ffi::CStr::from_ptr(buffer.as_ptr() as *const c_char).to_str() {
                return c_str.to_string();
            }
        }
    }
    String::new()
}

fn set_property(key: &str, value: &str) {
    let c_key = CString::new(key).unwrap();
    let c_value = CString::new(value).unwrap();
    unsafe {
        __system_property_set(c_key.as_ptr(), c_value.as_ptr());
    };
}