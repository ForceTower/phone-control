import asyncio
import re
from dataclasses import dataclass

from pymobiledevice3 import usbmux
from pymobiledevice3.lockdown import create_using_usbmux

from phone_control.android import AndroidPhone, find_adb, run_adb
from phone_control.ios import IPhone
from phone_control.screen import PhoneError

Phone = IPhone | AndroidPhone


@dataclass(frozen=True)
class Device:
    id: str
    platform: str
    name: str

    def describe(self) -> str:
        return f"{self.id}: {self.name} ({self.platform})"


class Phones:
    def __init__(self) -> None:
        self._open: dict[str, Phone] = {}

    async def get(self, device_id: str | None) -> Phone:
        if device_id in self._open:
            return self._open[device_id]
        devices = await list_devices()
        if device_id is not None:
            devices = [device for device in devices if device.id == device_id]
        if not devices:
            wanted = f"The phone {device_id} is" if device_id else "No phone is"
            raise PhoneError(f"{wanted} not connected. Check the cable, and that the phone trusts this computer.")
        if len(devices) > 1:
            options = "\n".join(device.describe() for device in devices)
            raise PhoneError(f"Several phones are connected. Pass one of these ids as device:\n{options}")
        (device,) = devices
        if device.id not in self._open:
            self._open[device.id] = IPhone(device.id) if device.platform == "iOS" else AndroidPhone(device.id)
        return self._open[device.id]

    async def close(self) -> None:
        await asyncio.gather(*(phone.close() for phone in self._open.values()))


async def list_devices() -> list[Device]:
    iphones, androids = await asyncio.gather(_list_iphones(), _list_androids())
    return iphones + androids


async def _list_iphones() -> list[Device]:
    try:
        connected = await usbmux.list_devices()
    except Exception:
        return []
    serials = dict.fromkeys(device.serial for device in connected if device.is_usb)
    return list(await asyncio.gather(*(_describe_iphone(serial) for serial in serials)))


async def _describe_iphone(serial: str) -> Device:
    try:
        async with asyncio.timeout(5):
            lockdown = await create_using_usbmux(serial=serial, autopair=False)
            try:
                info = lockdown.short_info
            finally:
                await lockdown.close()
        return Device(serial, "iOS", f"{info['DeviceName']}, iOS {info['ProductVersion']}")
    except Exception:
        return Device(serial, "iOS", "iPhone")


async def _list_androids() -> list[Device]:
    if find_adb() is None:
        return []
    output = (await run_adb("devices", "-l")).decode()
    return [
        Device(serial, "Android", model.replace("_", " "))
        for serial, model in re.findall(r"^(\S+)\s+device\b.*?\bmodel:(\S+)", output, re.MULTILINE)
    ]
