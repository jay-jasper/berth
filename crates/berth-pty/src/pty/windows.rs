//! Windows ConPTY：优先加载随包的 conpty.dll（需同目录的 OpenConsole.exe），否则用系统 kernel32。
//! 子进程用 PROC_THREAD_ATTRIBUTE_JOB_LIST 直接放进 KILL_ON_JOB_CLOSE 的 Job Object（docs/03 第 5.3 节）。

use crate::cmdline::build_command_line;
use crate::pty::winspawn::{environment_block, resolve_program};
use crate::spawn::SpawnSpec;
use std::ffi::{OsStr, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HANDLE, HMODULE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

type CreateFn = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type ResizeFn = unsafe extern "system" fn(HPCON, COORD) -> i32;
type CloseFn = unsafe extern "system" fn(HPCON);

/// kill_tree 在宽限期内查询 Job 是否已空的间隔。
/// 关闭伪控制台后等进程自己退出的时间上限（见 `kill_tree`）。
const CONSOLE_CLOSE_GRACE: Duration = Duration::from_secs(3);
const KILL_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConptySource {
    Bundled(PathBuf),
    System,
}

struct ConptyApi {
    create: CreateFn,
    resize: ResizeFn,
    close: CloseFn,
    source: ConptySource,
}

/// 进程内只加载一次；加载失败的原因也缓存下来。
static CONPTY: OnceLock<Result<ConptyApi, String>> = OnceLock::new();

fn conpty() -> io::Result<&'static ConptyApi> {
    CONPTY
        .get_or_init(ConptyApi::load)
        .as_ref()
        .map_err(|e| io::Error::other(e.clone()))
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// 以 NUL 结尾的宽字符串；内容里带 NUL 时报错，而不是被系统悄悄截断。
fn wide(s: &OsStr) -> io::Result<Vec<u16>> {
    let mut v: Vec<u16> = s.encode_wide().collect();
    if v.contains(&0) {
        return Err(invalid("string contains NUL"));
    }
    v.push(0);
    Ok(v)
}

fn coord(cols: u16, rows: u16) -> io::Result<COORD> {
    match (i16::try_from(cols), i16::try_from(rows)) {
        (Ok(x), Ok(y)) if x > 0 && y > 0 => Ok(COORD { X: x, Y: y }),
        _ => Err(invalid("terminal size out of range")),
    }
}

impl ConptyApi {
    fn load() -> Result<ConptyApi, String> {
        for dir in bundled_dirs() {
            let Ok(dll) = wide(dir.join("conpty.dll").as_os_str()) else {
                continue;
            };
            // SAFETY: dll 是以 NUL 结尾的绝对路径。
            let module = unsafe { LoadLibraryW(dll.as_ptr()) };
            // SAFETY: module 来自 LoadLibraryW（可能为空）；conpty.dll 以同样的签名导出这三个符号。
            if let Some(api) = unsafe { Self::from_module(module, ConptySource::Bundled(dir)) } {
                return Ok(api);
            }
        }
        let kernel32: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
        // SAFETY: 以 NUL 结尾的字符串；kernel32 始终已加载。
        let module = unsafe { GetModuleHandleW(kernel32.as_ptr()) };
        // SAFETY: module 是 kernel32 的句柄或空。
        unsafe { Self::from_module(module, ConptySource::System) }
            .ok_or_else(|| "CreatePseudoConsole is not available".to_owned())
    }

    /// # Safety
    /// `module` 必须是有效模块句柄或空；模块导出的三个符号必须是 ConPTY 的签名。
    unsafe fn from_module(module: HMODULE, source: ConptySource) -> Option<ConptyApi> {
        if module.is_null() {
            return None;
        }
        // SAFETY: 符号名以 NUL 结尾；transmute 到与导出一致的函数签名（由调用方保证）。
        unsafe {
            let create = GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast())?;
            let resize = GetProcAddress(module, c"ResizePseudoConsole".as_ptr().cast())?;
            let close = GetProcAddress(module, c"ClosePseudoConsole".as_ptr().cast())?;
            Some(ConptyApi {
                create: std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateFn>(
                    create,
                ),
                resize: std::mem::transmute::<unsafe extern "system" fn() -> isize, ResizeFn>(
                    resize,
                ),
                close: std::mem::transmute::<unsafe extern "system" fn() -> isize, CloseFn>(close),
                source,
            })
        }
    }
}

/// 随包 ConPTY 的候选目录：必须是绝对路径，且同时含 conpty.dll 与 OpenConsole.exe。
/// 环境变量 `BERTH_CONPTY_DIR` 只在 debug 构建里生效（开发与 CI 测试用）；
/// release 构建只看可执行文件所在目录，避免被环境变量指到别处加载 DLL。
fn bundled_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(debug_assertions)
        && let Some(dir) = std::env::var_os("BERTH_CONPTY_DIR")
    {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    dirs.retain(|dir| {
        dir.is_absolute()
            && dir.join("conpty.dll").is_file()
            && dir.join("OpenConsole.exe").is_file()
    });
    dirs
}

pub fn conpty_source() -> io::Result<ConptySource> {
    conpty().map(|api| api.source.clone())
}

pub struct Pty {
    api: &'static ConptyApi,
    hpc: Mutex<Option<HPCON>>,
    input: File,
    output: File,
    /// 还活着的 `reader()` 返回值的个数；为 0 时关闭伪控制台要自己把输出读走。
    readers: Arc<AtomicUsize>,
    process: OwnedHandle,
    job: OwnedHandle,
    pid: u32,
}

/// `Pty::reader()` 的返回值：读输出管道，丢弃时把活跃读者计数减一。
struct OutputReader {
    file: File,
    readers: Arc<AtomicUsize>,
}

impl Read for OutputReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }
}

impl Drop for OutputReader {
    fn drop(&mut self) {
        self.readers.fetch_sub(1, Ordering::SeqCst);
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut r, mut w): (HANDLE, HANDLE) = (null_mut(), null_mut());
    // SAFETY: 输出参数指向本地变量；安全属性为空，句柄不可继承。
    if unsafe { CreatePipe(&mut r, &mut w, null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreatePipe 成功后两个句柄归我们所有。
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(r as RawHandle),
            OwnedHandle::from_raw_handle(w as RawHandle),
        )
    })
}

fn kill_on_close_job() -> io::Result<OwnedHandle> {
    // SAFETY: 无名 Job，默认安全属性。
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW 成功后句柄归我们所有。
    let job = unsafe { OwnedHandle::from_raw_handle(job as RawHandle) };
    // SAFETY: 结构体全零是合法初值。
    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    // 不设 BREAKAWAY_OK（docs/03 第 5.3 节）：pane 里启动的所有进程都随 Job 结束。
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: 指针与长度描述同一个结构体。
    let ok = unsafe {
        SetInformationJobObject(
            job.as_raw_handle() as HANDLE,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

impl Pty {
    pub fn spawn(spec: &SpawnSpec) -> io::Result<Pty> {
        let argv0 = spec.argv.first().ok_or_else(|| invalid("empty argv"))?;
        let api = conpty()?;
        // 先做不需要系统资源的准备：可执行文件、环境块与尺寸有问题时不创建伪控制台。
        let program = resolve_program(argv0, &spec.cwd, &spec.env)?;
        let env = environment_block(&spec.env)?;
        let size = coord(spec.cols, spec.rows)?;
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let mut hpc: HPCON = 0;
        // SAFETY: 两个管道句柄有效；hpc 是输出参数。
        let hr = unsafe {
            (api.create)(
                size,
                in_read.as_raw_handle() as HANDLE,
                out_write.as_raw_handle() as HANDLE,
                0,
                &mut hpc,
            )
        };
        // conhost 已经拿到自己的副本；我们这边必须关掉，输出管道才会在 conhost 退出时得到 EOF。
        drop(in_read);
        drop(out_write);
        if hr < 0 {
            return Err(io::Error::other(format!(
                "CreatePseudoConsole failed: 0x{:08x}",
                hr as u32
            )));
        }
        let started = kill_on_close_job().and_then(|job| {
            let (process, pid) = spawn_attached(spec, &program, &env, hpc, &job)?;
            Ok((job, process, pid))
        });
        let (job, process, pid) = match started {
            Ok(v) => v,
            Err(e) => {
                // 先关掉输出管道的读端再关伪控制台：build 26100 之前的系统 conhost 会等自己退出，
                // 管道没人读也没关时可能卡住（Microsoft Learn: ClosePseudoConsole）。
                drop(out_read);
                drop(in_write);
                // SAFETY: hpc 来自成功的 CreatePseudoConsole，只在这里关闭一次。
                unsafe { (api.close)(hpc) };
                return Err(e);
            }
        };
        Ok(Pty {
            api,
            hpc: Mutex::new(Some(hpc)),
            input: File::from(in_write),
            output: File::from(out_read),
            readers: Arc::new(AtomicUsize::new(0)),
            process,
            job,
            pid,
        })
    }

    /// 返回的读者必须一直读到 EOF 或被丢弃：只要还有读者活着，`Pty` 就不会自己去读输出。
    pub fn reader(&self) -> io::Result<Box<dyn Read + Send>> {
        let file = self.output.try_clone()?;
        self.readers.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(OutputReader {
            file,
            readers: self.readers.clone(),
        }))
    }

    pub fn writer(&self) -> io::Result<Box<dyn Write + Send>> {
        Ok(Box::new(self.input.try_clone()?))
    }

    /// ConPTY 的窗口大小里没有像素。
    pub fn set_cell_pixels(&self, _width: u16, _height: u16) {}

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        let size = coord(cols, rows)?;
        let guard = self.hpc.lock().expect("hpc mutex poisoned");
        let Some(hpc) = *guard else { return Ok(()) };
        // SAFETY: hpc 仍在 Mutex 里，说明尚未交给 close_console 关闭。ResizePseudoConsole 只向
        // conhost 的信号管道写一条消息，不会长时间占着锁。
        let hr = unsafe { (self.api.resize)(hpc, size) };
        if hr < 0 {
            return Err(io::Error::other(format!(
                "ResizePseudoConsole failed: 0x{:08x}",
                hr as u32
            )));
        }
        Ok(())
    }

    pub fn root_pid(&self) -> u32 {
        self.pid
    }

    /// 阻塞到根进程退出，然后关闭伪控制台，让输出管道得到 EOF。
    pub fn wait(&self) -> io::Result<i32> {
        let h = self.process.as_raw_handle() as HANDLE;
        // SAFETY: 进程句柄在 self 生命周期内有效。
        if unsafe { WaitForSingleObject(h, INFINITE) } != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: 同上；code 是输出参数。
        if unsafe { GetExitCodeProcess(h, &mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        self.close_console();
        Ok(code as i32)
    }

    /// 温和步骤是关闭伪控制台（conhost 向仍连着的进程发 CTRL_CLOSE_EVENT）；
    /// Job 里的进程全部退出就提前返回，宽限期到了还有进程则 TerminateJobObject。
    pub fn kill_tree(&self, grace: Duration) -> io::Result<()> {
        self.close_console();
        // 关闭伪控制台并不会让客户端进程退出：CI（windows-2025，随包 ConPTY 1.25）上实测
        // cmd.exe 与它的子进程在 ClosePseudoConsole 之后一直活着，CTRL_CLOSE_EVENT 没有生效。
        // 所以 Windows 上只给 CONSOLE_CLOSE_GRACE 让进程自己退出，之后结束整个 Job。
        let deadline = Instant::now() + grace.min(CONSOLE_CLOSE_GRACE);
        let trace = std::env::var_os("BERTH_PTY_TRACE").is_some();
        let start = Instant::now();
        let mut last_trace = None::<Instant>;
        loop {
            // 查询失败时当作还有进程，走到宽限期结束后的强制结束。
            let active = self.active_processes();
            if trace && last_trace.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                last_trace = Some(Instant::now());
                eprintln!(
                    "berth-pty trace: kill_tree t={:?} active={active:?} members={:?}",
                    start.elapsed(),
                    self.job_members()
                );
            }
            if matches!(active, Ok(0)) {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            thread::sleep(left.min(KILL_POLL));
        }
        // SAFETY: Job 句柄在 self 生命周期内有效。
        if unsafe { TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// 诊断用（`BERTH_PTY_TRACE`）：Job 里的进程号与程序路径。
    fn job_members(&self) -> Vec<(usize, String)> {
        #[repr(C)]
        struct List {
            head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
            more: [usize; 63],
        }
        // SAFETY: 全零是合法初值；结构体前部就是 JOBOBJECT_BASIC_PROCESS_ID_LIST，后面留出 63 个位置。
        let mut list: List = unsafe { zeroed() };
        // SAFETY: 指针与长度描述同一块内存；Job 句柄在 self 生命周期内有效。
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle() as HANDLE,
                JobObjectBasicProcessIdList,
                &mut list as *mut _ as *mut c_void,
                size_of::<List>() as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return Vec::new();
        }
        let count = (list.head.NumberOfProcessIdsInList as usize).min(64);
        // SAFETY: ProcessIdList 后面紧跟 `more`，共 64 个连续的 usize。
        let ids = unsafe { std::slice::from_raw_parts(list.head.ProcessIdList.as_ptr(), count) };
        ids.iter()
            .map(|&pid| {
                let mut name = [0u16; 260];
                let mut len = name.len() as u32;
                // SAFETY: 只查询进程映像路径；句柄用完即关。
                let path = unsafe {
                    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
                    if h.is_null() {
                        String::from("?")
                    } else {
                        let ok = QueryFullProcessImageNameW(
                            h,
                            PROCESS_NAME_WIN32,
                            name.as_mut_ptr(),
                            &mut len,
                        );
                        windows_sys::Win32::Foundation::CloseHandle(h);
                        if ok == 0 {
                            String::from("?")
                        } else {
                            String::from_utf16_lossy(&name[..len as usize])
                        }
                    }
                };
                (pid, path)
            })
            .collect()
    }

    /// Job 里还没退出的进程数。
    fn active_processes(&self) -> io::Result<u32> {
        // SAFETY: 结构体全零是合法初值。
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        // SAFETY: 指针与长度描述同一个结构体；Job 句柄在 self 生命周期内有效。
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw_handle() as HANDLE,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut c_void,
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.ActiveProcesses)
    }

    /// 关闭伪控制台，只生效一次，不阻塞调用方，也不在持有 `hpc` 锁时调用 ClosePseudoConsole。
    ///
    /// build 26100 之前的系统 conhost 里 ClosePseudoConsole 会一直等到 conhost 退出，而 conhost
    /// 退出前要把剩余输出写进管道（Microsoft Learn: ClosePseudoConsole）。所以：
    /// - ClosePseudoConsole 放到单独的线程里调用；
    /// - 此刻没有活着的读者时，再起一个线程把输出读到 EOF 并丢弃。有读者时由读者负责读。
    fn close_console(&self) {
        let taken = self.hpc.lock().expect("hpc mutex poisoned").take();
        let Some(hpc) = taken else { return };
        if self.readers.load(Ordering::SeqCst) == 0
            && let Ok(mut output) = self.output.try_clone()
        {
            let drain = move || {
                let _ = io::copy(&mut output, &mut io::sink());
            };
            // 线程起不来时不读：伪控制台最迟在 Pty 被丢弃、输出管道读端关闭后也能结束。
            let _ = thread::Builder::new()
                .name("berth-pty-drain".into())
                .spawn(drain);
        }
        let close = self.api.close;
        let trace = std::env::var_os("BERTH_PTY_TRACE").is_some();
        // SAFETY: hpc 刚从 Mutex 里取走，别处不会再用；只关闭这一次。
        let closer = move || {
            let start = Instant::now();
            unsafe { close(hpc) };
            if trace {
                eprintln!(
                    "berth-pty trace: ClosePseudoConsole returned after {:?}",
                    start.elapsed()
                );
            }
        };
        if thread::Builder::new()
            .name("berth-pty-close".into())
            .spawn(closer)
            .is_err()
        {
            // SAFETY: 线程没起来，closer 没有运行过；hpc 仍然只关闭这一次。
            unsafe { close(hpc) };
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.close_console();
    }
}

fn spawn_attached(
    spec: &SpawnSpec,
    program: &Path,
    env: &[u16],
    hpc: HPCON,
    job: &OwnedHandle,
) -> io::Result<(OwnedHandle, u32)> {
    let application = wide(program.as_os_str())?;
    let cwd = wide(spec.cwd.as_os_str())?;
    let mut cmdline = build_command_line(&spec.argv);
    if cmdline.contains(&0) {
        return Err(invalid("argv contains NUL"));
    }
    cmdline.push(0);

    let mut size = 0usize;
    // SAFETY: 第一次调用只查询所需大小，预期返回失败。
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut size) };
    // 用 usize 数组保证属性表按指针大小对齐。
    let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
    let attrs = buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
    // SAFETY: buf 至少有上一步给出的 size 字节。
    if unsafe { InitializeProcThreadAttributeList(attrs, 2, 0, &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let jobs = [job.as_raw_handle() as HANDLE];
    // SAFETY: 伪控制台属性按 ConPTY 文档直接传 HPCON 值；Job 列表传句柄数组指针，jobs 活到
    // DeleteProcThreadAttributeList 之后。
    let ok = unsafe {
        UpdateProcThreadAttribute(
            attrs,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            hpc as *const c_void,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ) != 0
            && UpdateProcThreadAttribute(
                attrs,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                jobs.as_ptr() as *const c_void,
                size_of::<HANDLE>(),
                null_mut(),
                null(),
            ) != 0
    };
    if !ok {
        let e = io::Error::last_os_error();
        // SAFETY: attrs 已初始化。
        unsafe { DeleteProcThreadAttributeList(attrs) };
        return Err(e);
    }
    // SAFETY: 全零是合法初值。
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    // 设 STARTF_USESTDHANDLES 并让三个标准句柄保持为空：否则本进程的标准句柄被重定向时
    //（持有进程的是 NUL，CI 里测试进程的是管道），系统会把它们复制给子进程，子进程就不接
    // 伪控制台了。Windows Terminal（ConptyConnection.cpp）与 Alacritty（tty/windows/conpty.rs）
    // 都这样做；背景见 microsoft/terminal 的 discussion #15814。
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.lpAttributeList = attrs;
    // SAFETY: 全零是合法初值。
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    // SAFETY: 所有指针在调用期间有效，字符串都以 NUL 结尾，cmdline 可写；env 是以两个 NUL 结尾的
    // Unicode 环境块。lpApplicationName 是已解析好的绝对路径，系统不再自己搜索可执行文件。
    // 不继承句柄（伪控制台经属性传入）。
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
            env.as_ptr() as *const c_void,
            cwd.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    let err = io::Error::last_os_error();
    // SAFETY: attrs 已初始化。
    unsafe { DeleteProcThreadAttributeList(attrs) };
    if created == 0 {
        return Err(err);
    }
    // SAFETY: CreateProcessW 成功后两个句柄归我们所有。
    let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess as RawHandle) };
    // SAFETY: 同上；主线程句柄用不到，立即关闭。
    drop(unsafe { OwnedHandle::from_raw_handle(pi.hThread as RawHandle) });
    Ok((process, pi.dwProcessId))
}
