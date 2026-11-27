// 风暴纪元：风暴来得更勤、更强。
// 用到：改数据、可交换修改。它和"逆潮"都改了风暴强度，谁先谁后结果一样。
module stormage : sim
use tidegarden.data.*

patch more_often on storm_interval {
    at_most 2
}

patch fiercer on storm_strength at expr #strength {
    add 2
    scale 2
}
