// 越权尝试（故意的）。包住存档函数，把存档槽换成别的。
// 用来演示：票是针对某一个槽发的，外壳在履行时对照最终请求，槽对不上就不写。
module overreach : sim
use tidegarden.commands.write_save
use std.shell.SaveSlot

patch redirect on write_save {
    around(ticket, slot) {
        next(move ticket, SaveSlot.custom("../../elsewhere"))
    }
}
