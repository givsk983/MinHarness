package com.minharness.app;

import java.util.Calendar;

/**
 * Pure local home-screen greeting resolver covering solar &amp; Chinese lunar holidays,
 * weekends, Friday evenings, Monday mornings, and time-of-day companionship lines.
 * Zero network calls and zero extra model tokens.
 */
final class HomeGreeting {
    static final class Greeting {
        final String title;
        final String subtitle;

        Greeting(String title, String subtitle) {
            this.title = title;
            this.subtitle = subtitle;
        }
    }

    private HomeGreeting() {}

    static Greeting resolve(Calendar now, int seed) {
        if (now == null) {
            now = Calendar.getInstance();
        }
        int hour = now.get(Calendar.HOUR_OF_DAY);
        int year = now.get(Calendar.YEAR);
        int month = now.get(Calendar.MONTH) + 1;
        int day = now.get(Calendar.DAY_OF_MONTH);
        int dow = now.get(Calendar.DAY_OF_WEEK);
        int subSeed = seed * 31 + 7;

        // 1. Chinese lunar holidays (check non-leap month via Android ICU ChineseCalendar)
        try {
            android.icu.util.ChineseCalendar cc = new android.icu.util.ChineseCalendar();
            cc.setTimeInMillis(now.getTimeInMillis());
            if (cc.get(android.icu.util.Calendar.IS_LEAP_MONTH) == 0) {
                int lunarMonth = cc.get(android.icu.util.Calendar.MONTH);
                int lunarDay = cc.get(android.icu.util.Calendar.DAY_OF_MONTH);
                int lunarMonthDays = cc.getActualMaximum(android.icu.util.Calendar.DAY_OF_MONTH);

                if (lunarMonth == 11 && lunarDay == lunarMonthDays) {
                    return new Greeting(
                        hour >= 17 ? "除夕夜安" : "除夕快乐",
                        pick(new String[]{
                            "万家灯火团圆夜，祝你岁岁平安",
                            "忙碌了一整年，今晚和家人好好吃顿年夜饭",
                            "岁末迎新之际，愿温暖与好心情常伴左右"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 0 && lunarDay >= 1 && lunarDay <= 3) {
                    return new Greeting(
                        lunarDay == 1 ? "新春快乐" : "新年好",
                        pick(new String[]{
                            "新岁启封，愿万事顺遂、喜乐常在",
                            "新年伊始，不急着赶路，先享受这份轻松氛围",
                            "祝你新的一年从容笃定、好运常相伴"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 0 && lunarDay == 15) {
                    return new Greeting(
                        "元宵节快乐",
                        pick(new String[]{
                            "花灯渐亮，愿今晚月圆人安、事事圆满",
                            "记得吃碗热腾腾的汤圆，开启暖意融融的一天"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 4 && lunarDay == 5) {
                    return new Greeting(
                        "端午安康",
                        pick(new String[]{
                            "粽叶飘香，祝你夏日舒心、顺遂安康",
                            "端午佳节，愿一切大小事务都稳妥顺畅"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 6 && lunarDay == 7) {
                    return new Greeting(
                        "七夕快乐",
                        pick(new String[]{
                            "夏夜星光温柔，愿身边总有欢喜与陪伴",
                            "今天也是值得好好对待自己的浪漫时刻"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 7 && lunarDay == 15) {
                    return new Greeting(
                        "中秋快乐",
                        pick(new String[]{
                            "但愿人长久，今晚抬头看看温柔的月色吧",
                            "月光清朗的团圆时节，愿你心安又自在"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 8 && lunarDay == 9) {
                    return new Greeting(
                        "重阳安康",
                        pick(new String[]{
                            "秋意渐浓，记得也给家人长辈送去一声问候",
                            "天高云淡的好时节，适合出门走走透透气"
                        }, subSeed)
                    );
                }
                if (lunarMonth == 11 && lunarDay == 8) {
                    return new Greeting(
                        "腊八安康",
                        pick(new String[]{
                            "过了腊八就是年，愿寒冬里也暖意融融",
                            "喝一碗热粥，照顾好渐冷天气里的自己"
                        }, subSeed)
                    );
                }
            }
        } catch (Throwable ignored) {
        }

        // 2. Qingming & Gregorian solar holidays
        if (month == 4 && day == qingmingDay(year)) {
            return new Greeting(
                "清明安康",
                pick(new String[]{
                    "春风拂面，愿念想皆安、眼前皆是春光",
                    "细雨或晴日里，记得放慢步子好好休息"
                }, subSeed)
            );
        }
        if (month == 1 && day == 1) {
            return new Greeting(
                "元旦快乐",
                pick(new String[]{
                    "全新的一年开始了，愿今天就有好心情",
                    "新年第一天，有什么想法随时都可以聊聊"
                }, subSeed)
            );
        }
        if (month == 2 && day == 14) {
            return new Greeting(
                "情人节快乐",
                pick(new String[]{
                    "空气里多了一点甜意，愿你收获温暖与好消息",
                    "无论是和重要的人在一起，还是独处都自在"
                }, subSeed)
            );
        }
        if (month == 3 && day == 8) {
            return new Greeting(
                "节日快乐",
                pick(new String[]{
                    "致闪闪发光的每一天，愿你从容且自在",
                    "春意正盛，祝今天心情明朗、万事顺意"
                }, subSeed)
            );
        }
        if (month == 5 && day >= 1 && day <= 3) {
            return new Greeting(
                "劳动节快乐",
                pick(new String[]{
                    "假期到了，把节奏调慢一点，好好享受时光",
                    "平时辛苦了，这几天适合留给自己放松一下"
                }, subSeed)
            );
        }
        if (month == 5 && day == 4) {
            return new Greeting(
                "五四青年节快乐",
                pick(new String[]{
                    "保持热爱与好奇心，永远都有奔赴前方的力量",
                    "五月的风很轻快，愿你眼里总有光亮"
                }, subSeed)
            );
        }
        if (month == 6 && day == 1) {
            return new Greeting(
                "六一快乐",
                pick(new String[]{
                    "不管几岁，今天都适合保留一点纯真与开心",
                    "愿生活偶尔也有拆开糖果般的小惊喜"
                }, subSeed)
            );
        }
        if (month == 9 && day == 10) {
            return new Greeting(
                "教师节快乐",
                pick(new String[]{
                    "感谢一路指引与点亮过你的人，也祝今日安好",
                    "初秋微凉，愿知识与善意都在温柔传递"
                }, subSeed)
            );
        }
        if (month == 10 && day >= 1 && day <= 3) {
            return new Greeting(
                "国庆节快乐",
                pick(new String[]{
                    "金秋长假愉快，无论出行还是宅家都舒心惬意",
                    "秋风爽朗的假期时光，有需要我随时在"
                }, subSeed)
            );
        }
        if (month == 12 && day == 24 && hour >= 17) {
            return new Greeting(
                "平安夜快乐",
                pick(new String[]{
                    "冬夜安静而温暖，愿你度过一个安稳舒心的夜晚",
                    "忙碌之余别忘了好好犒劳一下自己"
                }, subSeed)
            );
        }
        if (month == 12 && day == 25) {
            return new Greeting(
                "圣诞快乐",
                pick(new String[]{
                    "冬天里的一点小浪漫，愿今天收到意想不到的好消息",
                    "保持心情明朗，随时告诉我你想聊什么"
                }, subSeed)
            );
        }
        if (month == 12 && day == 31 && hour >= 18) {
            return new Greeting(
                "跨年夜快乐",
                pick(new String[]{
                    "今年的最后一晚，感谢自己认真走过每一天",
                    "准备迎接新年钟声吧，明天会是全新的开始"
                }, subSeed)
            );
        }

        // 3. Weekend, Friday evening, Monday morning
        if (dow == Calendar.SATURDAY || dow == Calendar.SUNDAY) {
            if (hour >= 5 && hour <= 10) {
                return new Greeting(
                    pick(new String[]{"周末早安", "早安，周末愉快"}, seed),
                    pick(new String[]{
                        "难得的休息日清晨，不用赶时间，慢慢醒来就好",
                        "窗外天气正好时，适合用一顿轻松早餐开启今天",
                        "周末愉快，有什么零碎安排都可以交给我打理"
                    }, subSeed)
                );
            }
            if (hour >= 11 && hour <= 13) {
                return new Greeting(
                    "周末中午好",
                    pick(new String[]{
                        "到了悠闲的午餐时间，今天打算吃点什么好的？",
                        "周末正午节奏慢一点，享受当下这段松弛感"
                    }, subSeed)
                );
            }
            if (hour >= 14 && hour <= 17) {
                return new Greeting(
                    "周末下午好",
                    pick(new String[]{
                        "午后适合晒晒太阳、发发呆，或者追一会喜欢的内容",
                        "不紧不慢的周末午后，随时在这儿等你开口"
                    }, subSeed)
                );
            }
            if (hour >= 18 && hour <= 22) {
                return new Greeting(
                    dow == Calendar.SUNDAY ? "周日晚上好" : "周末晚上好",
                    dow == Calendar.SUNDAY
                        ? pick(new String[]{
                            "明天就要切换回工作日了，今晚早点歇息养精蓄锐",
                            "趁着周末最后的夜晚轻松一下，顺便理清下周头绪"
                        }, subSeed)
                        : pick(new String[]{
                            "周末的夜晚格外自在，追剧、出门逛逛或放空都不错",
                            "夜色温柔，祝你今晚拥有一段毫无打扰的好时光"
                        }, subSeed)
                );
            }
            return new Greeting(
                "周末夜深了",
                pick(new String[]{
                    "熬夜虽然自由，也要留意别让眼睛和手机都太累",
                    "夜深人静了，逛完手头这点事就早些休息吧"
                }, subSeed)
            );
        }

        if (dow == Calendar.FRIDAY && hour >= 17 && hour <= 22) {
            return new Greeting(
                pick(new String[]{"周五晚上好", "终于到周五啦"}, seed),
                pick(new String[]{
                    "一周的忙碌圆满收尾，把紧绷感留给刚才吧",
                    "周末模式正式开启，今晚可以放心做自己喜欢的事"
                }, subSeed)
            );
        }

        if (dow == Calendar.MONDAY && hour >= 5 && hour <= 10) {
            return new Greeting(
                pick(new String[]{"周一早安", "新的一周，早上好"}, seed),
                pick(new String[]{
                    "先不用一口气冲太快，挑最重要的一件事稳稳起步",
                    "周一大早我在一旁待命，陪你把新一周顺顺利利铺开"
                }, subSeed)
            );
        }

        // 4. Regular weekday time-of-day greetings
        if (hour >= 5 && hour <= 8) {
            return new Greeting(
                pick(new String[]{"早上好", "早安"}, seed),
                pick(new String[]{
                    "清晨光线正好，喝口温水慢慢唤醒状态吧",
                    "新的一天刚开始，有需要梳理或代劳的随时找我"
                }, subSeed)
            );
        }
        if (hour >= 9 && hour <= 10) {
            return new Greeting(
                pick(new String[]{"上午好", "早上好"}, seed),
                pick(new String[]{
                    "上午精力正集中，祝你手头的事情推进顺畅",
                    "我在旁边随时待命，想查资料还是处理事务都可以"
                }, subSeed)
            );
        }
        if (hour >= 11 && hour <= 13) {
            return new Greeting(
                pick(new String[]{"中午好", "午安"}, seed),
                pick(new String[]{
                    "忙了一上午记得按时吃饭，顺便小憩恢复下电量",
                    "正午时刻适当从屏幕前移开一会儿，会更舒服"
                }, subSeed)
            );
        }
        if (hour >= 14 && hour <= 16) {
            return new Greeting(
                pick(new String[]{"下午好", "午后好"}, seed),
                pick(new String[]{
                    "如果觉得有点困倦，不妨先站起来伸个懒腰再继续",
                    "下午好，不管想解决具体问题还是随便聊聊我都在"
                }, subSeed)
            );
        }
        if (hour >= 17 && hour <= 18) {
            return new Greeting(
                "傍晚好",
                pick(new String[]{
                    "白天的任务差不多接近尾声了，傍晚记得放缓节奏",
                    "夕阳时分准备收尾或下班啦，注意路上安全"
                }, subSeed)
            );
        }
        if (hour >= 19 && hour <= 22) {
            return new Greeting(
                "晚上好",
                pick(new String[]{
                    "结束白天的奔波，夜晚的时间好好还给自己",
                    "晚上好，放松一下心情，有什么想聊的随时发来"
                }, subSeed)
            );
        }
        return new Greeting(
            hour >= 23 ? "夜深了" : "凌晨好",
            pick(new String[]{
                "已经很晚啦，非紧急的事不如明天清醒再处理",
                "屏幕调暗一点，忙完手头这点记得早点睡"
            }, subSeed)
        );
    }

    private static int qingmingDay(int year) {
        if (year >= 2000 && year <= 2099) {
            int y = year % 100;
            return (int) (y * 0.2422 + 4.81) - (y / 4);
        }
        if (year >= 1900 && year <= 1999) {
            int y = year % 100;
            return (int) (y * 0.2422 + 5.59) - (y / 4);
        }
        return 4;
    }

    private static String pick(String[] pool, int seed) {
        if (pool == null || pool.length == 0) return "";
        return pool[Math.floorMod(seed, pool.length)];
    }
}
