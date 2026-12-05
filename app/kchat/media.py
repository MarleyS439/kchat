"""
Mídia do KChat (teste): preparo de fotos, gravação de voz, reprodução de áudio
e avisos de compatibilidade com o app BitChat.

Formatos iguais aos do app oficial:
  * foto: JPEG, lado maior 512 px, qualidade 85
  * voz:  M4A (AAC), 16 kHz, mono, ~20 kbps
"""
from __future__ import annotations

import os
import time
from typing import List, Optional

from PyQt6.QtCore import QMimeDatabase, QObject, Qt, QTimer, QUrl, pyqtSignal
from PyQt6.QtGui import QImage, QImageReader

from kchat.i18n import _

MAX_FILE_BYTES = 2 * 1024 * 1024
IMAGE_MAX_SIDE = 512
IMAGE_QUALITY = 85
VOICE_MAX_SECONDS = 40
# Limites do app BitChat oficial (Android): DM até 256 fragmentos; remontagem até 1 MiB.
BITCHAT_APP_DM_LIMIT = 256 * 450
BITCHAT_APP_PUBLIC_LIMIT = 1024 * 1024

_mime_db = QMimeDatabase()


def outgoing_dir() -> str:
    base = os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache"))
    path = os.path.join(base, "kchat", "outgoing")
    os.makedirs(path, exist_ok=True)
    return path


def cleanup_outgoing(max_age_days: int = 7):
    """Apaga fotos reduzidas/gravações antigas do cache."""
    cutoff = time.time() - max_age_days * 86400
    try:
        for name in os.listdir(outgoing_dir()):
            p = os.path.join(outgoing_dir(), name)
            if os.path.isfile(p) and os.path.getmtime(p) < cutoff:
                os.remove(p)
    except OSError:
        pass


def mime_of(path_or_name: str) -> str:
    return _mime_db.mimeTypeForFile(path_or_name).name()


def kind_of(mime: str) -> str:
    if mime.startswith("image/"):
        return "image"
    if mime.startswith("audio/"):
        return "audio"
    return "file"


def icon_name_for(mime: str) -> str:
    mt = _mime_db.mimeTypeForName(mime)
    return mt.iconName() if mt.isValid() else "application-octet-stream"


def human_size(n: int) -> str:
    if n < 1024:
        return f"{n} B"
    if n < 1024 * 1024:
        return f"{n / 1024:.1f} KB"
    return f"{n / 1048576:.2f} MB"


def prepare_image(path: str, max_side: int = IMAGE_MAX_SIDE, quality: int = IMAGE_QUALITY) -> Optional[str]:
    """Reduz a foto como o app BitChat faz (JPEG, lado maior 512 px). Respeita a rotação EXIF."""
    reader = QImageReader(path)
    reader.setAutoTransform(True)
    img: QImage = reader.read()
    if img.isNull():
        return None
    if max(img.width(), img.height()) > max_side:
        img = img.scaled(max_side, max_side, Qt.AspectRatioMode.KeepAspectRatio,
                         Qt.TransformationMode.SmoothTransformation)
    if img.hasAlphaChannel():
        img = img.convertToFormat(QImage.Format.Format_RGB32)  # JPEG não tem transparência
    stem = os.path.splitext(os.path.basename(path))[0][:40] or "photo"
    out = os.path.join(outgoing_dir(), f"{stem}_{int(time.time() * 1000)}.jpg")
    return out if img.save(out, "JPEG", quality) else None


def compat_warnings(mime: str, size: int, private: bool) -> List[str]:
    """Avisos para quem recebe no app BitChat (celular). Entre KChats, até 2 MB funciona."""
    warns = []
    if kind_of(mime) == "file":
        warns.append(_("The BitChat app only shows photos and audio, so this file may not appear there "
                       "(it works normally between KChats)."))
    if private and size > BITCHAT_APP_DM_LIMIT:
        warns.append(_("In a private chat, the BitChat app accepts up to ~{size} KB; "
                       "above that, only another KChat receives it.").format(size=BITCHAT_APP_DM_LIMIT // 1024))
    elif not private and size > BITCHAT_APP_PUBLIC_LIMIT:
        warns.append(_("In #mesh, the BitChat app accepts up to 1 MB; above that, only another KChat receives it."))
    return warns


def estimate_seconds(size: int) -> int:
    """Tempo aproximado de envio: ~440 bytes a cada 20 ms."""
    return max(1, int(size / 440 * 0.02) + 1)


# ---------------------------------------------------------------------------
# Gravação e reprodução (QtMultimedia é carregado só quando usado)
# ---------------------------------------------------------------------------

def multimedia_available() -> bool:
    import importlib.util
    try:
        return importlib.util.find_spec("PyQt6.QtMultimedia") is not None
    except (ImportError, ValueError):
        return False


class VoiceRecorder(QObject):
    """Grava mensagem de voz no formato do BitChat. Para sozinho em VOICE_MAX_SECONDS."""
    tick = pyqtSignal(int)            # segundos gravados
    finished = pyqtSignal(str)        # caminho do .m4a
    failed = pyqtSignal(str)

    def __init__(self, parent=None):
        super().__init__(parent)
        from PyQt6.QtMultimedia import QAudioInput, QMediaCaptureSession, QMediaDevices, QMediaFormat, QMediaRecorder
        self._QMediaRecorder = QMediaRecorder
        self._devices = QMediaDevices
        self._session = QMediaCaptureSession(self)
        self._input = QAudioInput(self)
        self._session.setAudioInput(self._input)
        self._rec = QMediaRecorder(self)
        self._session.setRecorder(self._rec)
        fmt = QMediaFormat(QMediaFormat.FileFormat.Mpeg4Audio)
        fmt.setAudioCodec(QMediaFormat.AudioCodec.AAC)
        self._rec.setMediaFormat(fmt)
        self._rec.setAudioSampleRate(16000)
        self._rec.setAudioChannelCount(1)
        self._rec.setAudioBitRate(20000)
        self._rec.setEncodingMode(QMediaRecorder.EncodingMode.ConstantBitRateEncoding)
        # No PyQt6, sinais com argumento enum (errorOccurred, recorderStateChanged) não
        # conectam. Usamos errorChanged (sem argumentos) e verificamos o estado por polling.
        self._rec.errorChanged.connect(self._on_error)
        self._stop_poll = QTimer(self)
        self._stop_poll.setInterval(50)
        self._stop_poll.timeout.connect(self._poll_stopped)
        self._stop_deadline = 0.0
        self._timer = QTimer(self)
        self._timer.setInterval(250)
        self._timer.timeout.connect(self._on_tick)
        self._started = 0.0
        self._path = ""
        self._cancelled = False
        self._active = False
        self._duration = 0.0

    @property
    def active(self) -> bool:
        return self._active

    def start(self) -> bool:
        if self._active:
            return True
        if not self._devices.audioInputs():
            self.failed.emit(_("No microphone found."))
            return False
        self._input.setDevice(self._devices.defaultAudioInput())
        self._path = os.path.join(outgoing_dir(), f"voice_{time.strftime('%Y%m%d_%H%M%S')}.m4a")
        self._rec.setOutputLocation(QUrl.fromLocalFile(self._path))
        self._cancelled = False
        self._active = True
        self._started = time.monotonic()
        self._rec.record()
        self._timer.start()
        return True

    def stop(self):
        """Termina e entrega o arquivo (sinal finished)."""
        if self._active and not self._stop_poll.isActive():
            self._timer.stop()
            self._duration = time.monotonic() - self._started
            self._rec.stop()
            self._stop_deadline = time.monotonic() + 5.0
            self._stop_poll.start()

    def cancel(self):
        if self._active:
            self._cancelled = True
            self.stop()

    def _on_tick(self):
        secs = int(time.monotonic() - self._started)
        self.tick.emit(secs)
        if secs >= VOICE_MAX_SECONDS:
            self.stop()

    def _on_error(self):
        msg = self._rec.errorString()
        if msg and self._active:
            self._active = False
            self._timer.stop()
            self._stop_poll.stop()
            self.failed.emit(_("Recording error: {error}").format(error=msg))

    def _poll_stopped(self):
        stopped = self._rec.recorderState() == self._QMediaRecorder.RecorderState.StoppedState
        if not stopped and time.monotonic() < self._stop_deadline:
            return
        self._stop_poll.stop()
        if not self._active:
            return
        self._active = False
        path = self._rec.actualLocation().toLocalFile() or self._path
        if self._cancelled:
            try:
                os.remove(path)
            except OSError:
                pass
            return
        if self._duration < 0.8:
            try:
                os.remove(path)
            except OSError:
                pass
            self.failed.emit(_("Recording too short: record for at least 1 second."))
            return
        if not os.path.exists(path) or os.path.getsize(path) == 0:
            self.failed.emit(_("The recording is empty (check the microphone)."))
            return
        self.finished.emit(path)


class AudioPlayer(QObject):
    """Um único player para as mensagens de voz (tocar uma pausa a anterior)."""
    changed = pyqtSignal()

    def __init__(self, parent=None):
        super().__init__(parent)
        from PyQt6.QtMultimedia import QAudioOutput, QMediaPlayer
        self._QMediaPlayer = QMediaPlayer
        self._player = QMediaPlayer(self)
        self._out = QAudioOutput(self)
        self._player.setAudioOutput(self._out)
        self._player.playbackStateChanged.connect(lambda *_: self.changed.emit())
        self._player.positionChanged.connect(lambda *_: self.changed.emit())
        self._player.durationChanged.connect(lambda *_: self.changed.emit())
        self.current = ""

    def toggle(self, path: str):
        if path == self.current and self.is_playing(path):
            self._player.pause()
            return
        if path != self.current:
            self.current = path
            self._player.setSource(QUrl.fromLocalFile(path))
        self._player.play()

    def stop(self):
        self._player.stop()

    def is_playing(self, path: str) -> bool:
        return path == self.current and \
            self._player.playbackState() == self._QMediaPlayer.PlaybackState.PlayingState

    def progress(self, path: str) -> tuple:
        """(posição_s, duração_s) se for o áudio atual."""
        if path != self.current:
            return (0, 0)
        return (self._player.position() // 1000, max(0, self._player.duration() // 1000))
