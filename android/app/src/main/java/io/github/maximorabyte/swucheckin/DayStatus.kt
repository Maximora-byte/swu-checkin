package io.github.maximorabyte.swucheckin

import org.json.JSONObject

// All supported check-in dates use Shanghai standard time (UTC+8).
internal fun shanghaiDay(epochMillis: Long = System.currentTimeMillis()): Long =
    (epochMillis + 8 * 3_600_000L) / 86_400_000L

internal enum class DayStatus(val title: String, val detail: String, val icon: Int) {
    Unknown("尚未查询", "通过校园账号查询今天的查寝安排。", R.drawable.ic_clock),
    Pending("今日待签到", "学校已返回待办，请确认本人在寝后提交。", R.drawable.ic_clock),
    Complete("今日已签到", "学校已确认今天的签到记录。", R.drawable.ic_check),
    NoTask("当前无待办", "学校当前未返回查寝任务。", R.drawable.ic_clock),
    Leave("请假期间", "学校请假记录显示当前无需签到。", R.drawable.ic_info),
    Failed("查询未确认", "请查看最近结果，再次查询学校记录。", R.drawable.ic_info);

    companion object {
        fun from(response: JSONObject): DayStatus = when {
            response.optString("error") in setOf("cancelled", "confirmation_expired") -> Unknown
            response.has("error") -> Failed
            else -> when (response.optString("status")) {
                "probe_pending" -> Pending
                "already_checked_in", "success" -> Complete
                "no_task" -> NoTask
                "on_leave" -> Leave
                else -> Failed
            }
        }
    }
}
