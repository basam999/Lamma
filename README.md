# Lamma

[![Download Lamma for Windows (64-bit)](docs/download.svg)](https://github.com/basam999/Lamma/releases/latest/download/Lamma-Setup.exe)

Lamma copies photos and videos from an iPhone to a Windows PC over USB. Your originals stay on the phone. You can browse the camera roll, filter by date and time, show favorites, or pick individual files.

By default, Lamma saves everything in one folder and keeps the original file names. It converts HEIC photos to JPG and MOV videos to MP4. You can turn either conversion off in Settings or save both versions. If `IMG_0001.JPG` already exists, Lamma saves the next copy as `IMG_0001 (1).JPG` to avoid overwriting it.

## Download and install

Windows 10 or 11 (64-bit) is required. Install Apple Devices so Windows can connect to your iPhone. For MOV conversion, install FFmpeg and make sure `ffmpeg.exe` is on your PATH.

1. [Download Lamma-Setup.exe](https://github.com/basam999/Lamma/releases/latest/download/Lamma-Setup.exe) or choose a version from [Releases](https://github.com/basam999/Lamma/releases).
2. Run the installer and choose English or Arabic. You can change the language and appearance later in Settings.
3. Connect your iPhone with a USB data cable. Unlock it and tap **Trust** if prompted.
4. Wait for the scan to finish, choose a folder, select your files, and click **Copy selected**.

For updates, open **Settings** and click **Check for updates**. If a newer version is available, review the changes and click **Download and install**. Lamma verifies the update and restarts after installation. Finish any transfers first.

To remove Lamma, run `uninstall.exe` in the installation folder or use **Installed apps** in Windows Settings. Your imported photos and videos stay in the folder you chose.
