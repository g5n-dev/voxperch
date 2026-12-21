//! 让 IO 回调注册与状态的生命周期一致。设备停止后仍须注销回调，
//! 尤其是切换输出重建 tap 时，不能留下指向旧状态的指针。

use cidre::{core_audio as ca, os};

// cidre 0.26.2 提供 create_io_proc_id，但缺少对应的注销封装。
extern "C" {
    fn AudioDeviceDestroyIOProcID(device: ca::Device, id: ca::DeviceIoProcId) -> os::Status;
}

pub(super) struct Registration<T> {
    device: ca::Device,
    id: ca::DeviceIoProcId,
    state: *mut T,
}

impl<T: Send + 'static> Registration<T> {
    pub(super) fn new(
        device: ca::Device,
        callback: ca::DeviceIoProc<1, 0, T>,
        state: T,
    ) -> os::Result<Self> {
        let state = Box::into_raw(Box::new(state));
        // HAL 在启动后独占访问这块稳定的堆内存，直至注销成功。
        match device.create_io_proc_id(callback, Some(unsafe { &mut *state })) {
            Ok(id) => Ok(Self { device, id, state }),
            Err(err) => {
                unsafe { drop(Box::from_raw(state)) };
                Err(err)
            }
        }
    }

    pub(super) fn start(&self) -> os::Result<ca::hardware::StartedDevice<&ca::Device>> {
        ca::device_start(&self.device, Some(self.id))
    }
}

impl<T> Drop for Registration<T> {
    fn drop(&mut self) {
        // StartedDevice 借用 self，保证先 Stop 再 Destroy。
        let status = unsafe { AudioDeviceDestroyIOProcID(self.device, self.id) };
        if status.is_ok() {
            unsafe { drop(Box::from_raw(self.state)) };
        } else {
            // 无法确定 HAL 是否还持有回调时，不释放其上下文以免悬空。
            log::warn!("AudioDeviceDestroyIOProcID failed: {status:?}");
        }
    }
}
