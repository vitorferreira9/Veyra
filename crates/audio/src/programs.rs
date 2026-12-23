//! Programas que aparecem no mixer de volume do Windows.

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::{CloseHandle, HANDLE, S_OK};
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};

use crate::device::Com;
use crate::{Context, Result};

/// Navegador embutido. Quem o abriu é o programa que a pessoa conhece, como o WhatsApp.
const EMBEDDED_BROWSER: &str = "msedgewebview2.exe";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Nome do executável em minúsculas. Continua valendo se o programa for reaberto.
    pub id: String,
    pub name: String,
    pub playing: bool,
}

/// Quem está no mixer agora, menos este programa e os sons do sistema.
pub fn programs() -> Result<Vec<Program>> {
    let _com = Com::enter()?;
    let mut found: Vec<Program> = Vec::new();
    for session in sessions()? {
        match found.iter_mut().find(|p| p.id == session.id) {
            Some(known) => known.playing |= session.playing,
            None => found.push(Program {
                name: description(&session.path).unwrap_or_else(|| stem(&session.path).into()),
                id: session.id,
                playing: session.playing,
            }),
        }
    }
    found.sort_by_key(|p| p.name.to_lowercase());
    Ok(found)
}

/// Processos que emitem o som dos programas pedidos. Exige COM na thread.
pub fn processes(ids: &[String]) -> Result<Vec<u32>> {
    let chosen: Vec<u32> =
        sessions()?.into_iter().filter(|s| ids.contains(&s.id)).map(|s| s.process).collect();
    Ok(outermost(&chosen, &Processes::now()?.parents))
}

struct Session {
    process: u32,
    id: String,
    path: String,
    playing: bool,
}

fn sessions() -> Result<Vec<Session>> {
    let processes = Processes::now()?;
    let own = std::process::id();
    // Capturar quem abriu o Veyra traria o som da própria sala de volta.
    let avoid: HashSet<u32> = std::iter::once(own).chain(ancestors(own, &processes.parents)).collect();
    let mut found = Vec::new();
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).context("MMDeviceEnumerator")?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).context("EnumAudioEndpoints")?;
        for index in 0..devices.GetCount().context("GetCount")? {
            // Uma placa desligada durante a leitura não impede as outras.
            let Ok(sessions) = devices
                .Item(index)
                .and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|manager| manager.GetSessionEnumerator())
            else {
                continue;
            };
            for index in 0..sessions.GetCount().unwrap_or(0) {
                let Ok(session) = sessions.GetSession(index).and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                let state = session.GetState().unwrap_or(AudioSessionStateExpired);
                let process = session.GetProcessId().unwrap_or(0);
                if state == AudioSessionStateExpired
                    || process == 0
                    || session.IsSystemSoundsSession() == S_OK
                    || avoid.contains(&process)
                    || ancestors(process, &processes.parents).any(|p| p == own)
                {
                    continue;
                }
                let Some(path) = image(processes.owner(process)) else { continue };
                found.push(Session {
                    process,
                    id: file_name(&path).to_lowercase(),
                    path,
                    playing: state == AudioSessionStateActive,
                });
            }
        }
    }
    Ok(found)
}

struct Processes {
    parents: HashMap<u32, u32>,
    names: HashMap<u32, String>,
}

impl Processes {
    fn now() -> Result<Self> {
        let mut all = Self { parents: HashMap::new(), names: HashMap::new() };
        unsafe {
            let snapshot = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).context("listar processos")?);
            let mut entry =
                PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(snapshot.0, &mut entry).is_ok();
            while more {
                let name = &entry.szExeFile;
                let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                all.parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
                all.names.insert(entry.th32ProcessID, String::from_utf16_lossy(&name[..end]).to_lowercase());
                more = Process32NextW(snapshot.0, &mut entry).is_ok();
            }
        }
        Ok(all)
    }

    /// O programa a que o processo pertence, do ponto de vista de quem usa.
    fn owner(&self, process: u32) -> u32 {
        let embedded = |id: &u32| self.names.get(id).is_some_and(|n| n == EMBEDDED_BROWSER);
        if !embedded(&process) {
            return process;
        }
        ancestors(process, &self.parents)
            .find(|id| !embedded(id))
            .filter(|id| self.names.contains_key(id))
            .unwrap_or(process)
    }
}

fn ancestors(process: u32, parents: &HashMap<u32, u32>) -> impl Iterator<Item = u32> + '_ {
    // Números de processo são reaproveitados e podem formar um ciclo.
    std::iter::successors(Some(process), |id| parents.get(id).copied().filter(|p| *p != 0)).skip(1).take(64)
}

/// A captura de um processo inclui os que ele abriu. Capturar os dois dobraria o som.
fn outermost(chosen: &[u32], parents: &HashMap<u32, u32>) -> Vec<u32> {
    let mut kept: Vec<u32> = chosen
        .iter()
        .copied()
        .filter(|id| !ancestors(*id, parents).any(|p| p != *id && chosen.contains(&p)))
        .collect();
    kept.sort_unstable();
    kept.dedup();
    kept
}

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn image(process: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    unsafe {
        let handle = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?);
        QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length).ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]))
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// Nome que o fabricante gravou no executável, como "Google Chrome".
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    let size = unsafe { GetFileVersionInfoSizeW(&path, None) };
    if size == 0 {
        return None;
    }
    // u32 para que a tabela de idiomas saia alinhada.
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    unsafe { GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()) }.ok()?;
    let query = |key: &str| {
        let (mut value, mut length) = (std::ptr::null_mut(), 0u32);
        let found = unsafe {
            VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(key), &mut value, &mut length)
        };
        (found.as_bool() && !value.is_null() && length > 0).then_some((value, length))
    };
    let (table, bytes) = query("\\VarFileInfo\\Translation").filter(|(_, bytes)| *bytes >= 4)?;
    // O Windows garante `bytes` válidos a partir de `table`, dentro de `data`.
    let [language, page] = unsafe { *table.cast::<[u16; 2]>() };
    debug_assert!(bytes >= 4);
    let (text, _) = query(&format!("\\StringFileInfo\\{language:04x}{page:04x}\\FileDescription"))?;
    let text = unsafe { PCWSTR(text.cast()).to_string() }.ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.chars().take(60).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_inside_another_is_captured_once() {
        let parents = HashMap::from([(10, 1), (20, 10), (30, 20), (40, 1)]);
        assert_eq!(outermost(&[30, 10, 40, 10], &parents), [10, 40]);
        assert_eq!(outermost(&[30], &parents), [30]);
    }

    #[test]
    fn a_reused_number_does_not_loop_forever() {
        let parents = HashMap::from([(10, 20), (20, 10)]);
        assert_eq!(ancestors(10, &parents).count(), 64);
        assert_eq!(outermost(&[10], &parents), [10]);
    }

    #[test]
    fn the_embedded_browser_belongs_to_who_opened_it() {
        let names = [(5, "whatsapp.root.exe"), (6, EMBEDDED_BROWSER), (7, EMBEDDED_BROWSER), (8, "chrome.exe")];
        let processes = Processes {
            parents: HashMap::from([(5, 1), (6, 5), (7, 6), (8, 5)]),
            names: names.map(|(id, name)| (id, name.to_string())).into(),
        };
        assert_eq!(processes.owner(7), 5);
        assert_eq!(processes.owner(8), 8);
    }

    #[test]
    fn the_mixer_can_be_read() {
        // Servidores de teste não têm placa de som, mas a leitura responde.
        for program in programs().unwrap_or_default() {
            assert!(!program.name.is_empty() && program.id == program.id.to_lowercase());
        }
        let windows = std::env::var("SystemRoot").unwrap();
        assert!(description(&format!("{windows}\\explorer.exe")).is_some());
    }
}
