# rustab

ตัวสลับหน้าต่างด้วย `⌘Tab` สำหรับ macOS เขียนด้วย Rust ขนาดเล็กและไม่ใช้ CPU ตอนว่าง

A small `⌘Tab` window switcher for macOS, written in Rust.

## ติดตั้ง

ต้องใช้ Mac ชิป Apple (M1 ขึ้นไป) และ macOS 14 ขึ้นไป ทดสอบจริงบน macOS 27.3 เท่านั้น

1. ดาวน์โหลด `rustab.dmg` จากหน้า [Releases](https://github.com/WinnerX36/Rustab-Macos/releases/latest)
2. เปิดไฟล์ แล้วลาก **rustab** ไปที่ **Applications**
3. เปิด rustab ครั้งแรก macOS จะบล็อก เพราะแอปยังไม่ผ่านการรับรอง (notarize) จาก Apple
   ไปที่ **System Settings > Privacy & Security** แล้วกด **Open Anyway**
4. เปิดสิทธิ์ให้ rustab ใน **Privacy & Security**:
   - **Accessibility** จำเป็น ใช้รับปุ่มและสลับหน้าต่าง
   - **Screen Recording** ใช้แสดงภาพหน้าต่าง และหาหน้าต่างใน Space อื่น
5. ปิดแอปสลับหน้าต่างตัวอื่นที่ใช้ `⌘Tab` เช่น AltTab

## Install

Requires Apple silicon and macOS 14 or later. Only tested on macOS 27.3.

1. Download `rustab.dmg` from [Releases](https://github.com/WinnerX36/Rustab-Macos/releases/latest).
2. Open it and drag **rustab** to **Applications**.
3. macOS blocks the first launch because the app is not notarized by Apple.
   Open **System Settings > Privacy & Security** and click **Open Anyway**.
4. Allow rustab under **Accessibility** (required) and **Screen Recording** (window images and windows on other Spaces).
5. Quit any other switcher that uses `⌘Tab`.

## ใช้งาน

| ปุ่ม | ผล |
|---|---|
| `⌘Tab` | เปิดรายการและเลื่อนไปข้างหน้า |
| `⌘⇧Tab` | เลื่อนกลับ |
| ปล่อย `⌘` | สลับไปหน้าต่างที่เลือก |
| `Esc` | ยกเลิก |

ตั้งค่าได้จากไอคอนบน menu bar: หน้าตา, การกรองหน้าต่าง, ปุ่มลัด, เมาส์, การแสดง และการปัดแทร็กแพด หน้าตั้งค่ามีภาพเคลื่อนไหวแสดงผลของแต่ละตัวเลือก
ถ้าซ่อนไอคอนไว้ เปิดแอป rustab ซ้ำเพื่อเรียกเมนู

Everything is set from the menu bar icon: appearance, window filters, shortcuts, mouse, display and trackpad swipes. Settings shows an animated preview of each option.

ภาพหน้าต่างอยู่ในหน่วยความจำเท่านั้น แอปไม่บันทึกภาพหรือชื่อหน้าต่าง และไม่ส่งข้อมูลออกจากเครื่อง

## Build

```
./bundle.sh        # rustab.app
./bundle.sh dmg    # rustab.app + rustab.dmg
```
