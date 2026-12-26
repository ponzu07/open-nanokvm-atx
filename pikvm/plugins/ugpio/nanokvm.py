"""OptionsメニューのSSHなどのスイッチとボタン。動かすのは/usr/bin/kvmd-nanokvm。"""

from typing import Any
from typing import Callable

from ...logging import get_logger

from ... import aioproc

from . import GpioDriverOfflineError
from . import UserGpioModes
from . import BaseUserGpioDriver

_COMMAND = "/usr/bin/kvmd-nanokvm"


class Plugin(BaseUserGpioDriver):
    @classmethod
    def get_modes(cls) -> set[str]:
        return set([UserGpioModes.OUTPUT])

    @classmethod
    def get_pin_validator(cls) -> Callable[[Any], Any]:
        return str

    async def read(self, pin: str) -> bool:
        (proc, _) = await aioproc.read_process([_COMMAND, pin])
        return (proc.returncode == 0)

    async def write(self, pin: str, state: bool) -> None:
        cmd = ["/usr/bin/sudo", "-n", _COMMAND, pin, ("on" if state else "off")]
        proc = await aioproc.log_process(cmd, get_logger(0), prefix=str(self))
        if proc.returncode != 0:
            raise GpioDriverOfflineError(self)

    def __str__(self) -> str:
        return "NanoKVM"
