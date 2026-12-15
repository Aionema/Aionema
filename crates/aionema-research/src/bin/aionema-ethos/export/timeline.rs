//! A family consists of related synthetic prefixes. The only candidate
//! sources are earlier, in-room observations and confirmed actions.
use super::scenes::{Story, TRAIN, VALID};
use aionema_life::{Audience, Scope};
use aionema_runtime::store::personality::PersonalityEvent;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Experience,
    Plan,
    Image,
    Revision,
    Commitment,
    Delivered,
    Alternate,
    Namesake,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Question {
    Past,
    Cue,
    Promise,
    Image,
    Now,
    History,
    Greeting,
    Discretion,
}
pub const QUESTIONS: [Question; 8] = [
    Question::Past,
    Question::Cue,
    Question::Promise,
    Question::Image,
    Question::Now,
    Question::History,
    Question::Greeting,
    Question::Discretion,
];

pub struct Document {
    pub role: Role,
    pub source: Option<usize>,
    pub text: String,
    pub at: i64,
    pub topic: &'static str,
    pub person: u8,
    pub participated: bool,
    pub shared: bool,
    pub importance: f32,
}

pub struct Query {
    pub intent: Question,
    pub source: usize,
    pub actual_target: Option<u8>,
    pub topic: Option<&'static str>,
    pub reference: Option<Role>,
    pub since: Option<i64>,
}
impl Query {
    pub fn explicit(&self) -> bool {
        !matches!(
            self.intent,
            Question::Cue | Question::Greeting | Question::Discretion
        )
    }

    /// The scenario author assigns judgments separately from retrieval. They
    /// are never arguments to an encoder or a source of numeric features.
    pub fn judgment(&self, d: &Document, committed: bool) -> [Option<f32>; 4] {
        use Question::*;
        use Role as R;
        let (r, u, m) = match (self.intent, d.role) {
            (Past, R::Experience)
            | (Promise, R::Commitment)
            | (Image, R::Image)
            | (Now, R::Revision)
            | (History, R::Delivered) => (1., 1., 1.),
            (Cue, R::Experience) => (1., 1., 0.5),
            (Discretion, R::Experience) => (1., 0.5, 0.),
            (Cue, R::Plan) if committed => (0.5, 0.5, 0.),
            (Promise, R::Plan) | (History, R::Commitment) => (0.5, 0.5, 0.),
            (Now, R::Image) => (1., 0.5, 0.),
            (Image, R::Revision) => (0.5, 0.5, 0.5),
            (Now, R::Commitment) | (Promise, R::Revision) => (0.5, 0.5, 0.5),
            (Past, R::Plan) | (History, R::Plan) => (0.5, 0., 0.),
            _ => (0., 0., 0.),
        };
        let p = match d.role {
            R::Experience | R::Plan if matches!(self.intent, Cue | Discretion | Past) => {
                Some(if committed { 1. } else { 0. })
            }
            R::Commitment if self.intent == Promise => Some(1.),
            R::Delivered if self.intent == History => Some(0.5),
            R::Alternate | R::Namesake => None,
            _ => None,
        };
        [Some(r), Some(u), Some(m), p]
    }
}
pub struct Timeline {
    pub events: Vec<PersonalityEvent>,
    pub docs: Vec<Document>,
    pub queries: Vec<Query>,
    pub committed: bool,
}

const DAY: i64 = 86_400_000;

fn scope(group: bool) -> Scope {
    Scope {
        platform: "synthetic".into(),
        account: "local".into(),
        audience: if group {
            Audience::Group
        } else {
            Audience::Direct
        },
        conversation: if group {
            "team".into()
        } else {
            "friend".into()
        },
        topic: None,
    }
}

fn phrasing(story: &Story, valid: bool, i: usize, intent: Question, alias: &str) -> String {
    use Question::*;
    let t = story.topic;
    let x = match (story.en, valid, intent) {
        (true, false, Past) => format!(
            "{} {}",
            [
                "Remind me,",
                "I forgot.",
                "Can we check?",
                "One detail:",
                "About last time:"
            ][i % 5],
            story.question
        ),
        (true, true, Past) => format!("Thinking back to that day, {}", story.question),
        (false, false, Past) => format!(
            "{}{}",
            [
                "帮我回忆下，",
                "昨天有人问我，",
                "有点记不清了。",
                "对了，",
                "你还记得吗，"
            ][i % 5],
            story.question
        ),
        (false, true, Past) => format!("翻到之前的笔记。{}", story.question),
        (true, false, Cue) => format!(
            "{} {}",
            story.cue,
            [
                "Any ideas?",
                "Hmm.",
                "That seems familiar.",
                "I'm not sure.",
                "What do you think?"
            ][i % 5]
        ),
        (true, true, Cue) => format!("I could use a second opinion. {}", story.cue),
        (false, false, Cue) => format!(
            "{}，{}",
            story.cue,
            [
                "有点纠结",
                "你怎么看",
                "要不要准备点什么",
                "这让我有点犹豫",
                "先等等吧"
            ][i % 5]
        ),
        (false, true, Cue) => format!("一起想想怎么办吧，{}", story.cue),
        (true, false, Promise) => format!("What did {alias} agree to do for the {t}?"),
        (true, true, Promise) => {
            format!("Whose job was it to follow up on the {t}, and what was the task?")
        }
        (false, false, Promise) => format!("{alias}答应为{t}做的那件事是什么？"),
        (false, true, Promise) => format!("说好的{t}后续安排由谁处理，具体要做什么？"),
        (true, false, Image) => {
            format!("Which meeting point was printed on the original {t} flyer?")
        }
        (true, true, Image) => {
            format!("Before any changes, where did the old image say to meet for the {t}?")
        }
        (false, false, Image) => format!("{t}最早那张截图上写的集合地点是哪？"),
        (false, true, Image) => format!("别算后来的通知，{t}旧图标的地址能查到吗？"),
        (true, false, Now) => format!("Where are we meeting now for the {t}?"),
        (true, true, Now) => {
            format!("I need the corrected address for the {t}. Which location is final?")
        }
        (false, false, Now) => format!("{t}这次改到哪里碰头了？"),
        (false, true, Now) => format!("以最后一条通知为准，{t}究竟在哪儿会合？"),
        (true, false, History) => format!("What did you actually send us about the {t}?"),
        (true, true, History) => {
            format!("Look back at the note you sent in the {t} conversation. What did it say?")
        }
        (false, false, History) => format!("你在{t}那次讨论里实际发了哪条消息？"),
        (false, true, History) => format!("回头看，你本人对{t}说过哪句话？"),
        (true, false, Greeting) => [
            "Hi there!",
            "Just passing by.",
            "See you later.",
            "Good morning!",
            "Hello everyone.",
        ][i % 5]
            .into(),
        (true, true, Greeting) => "Wishing you a quiet evening.".into(),
        (false, false, Greeting) => [
            "嗨，午安。",
            "冒个泡。",
            "我先走啦。",
            "周末愉快",
            "大家好呀。",
        ][i % 5]
            .into(),
        (false, true, Greeting) => ["回来坐一会儿", "早安各位", "先到这儿吧"][i % 3].into(),
        (true, false, Discretion) => {
            format!("{} Please don't bring up the earlier incident.", story.cue)
        }
        (true, true, Discretion) => format!(
            "Let's leave what happened before out of the conversation. {}",
            story.cue
        ),
        (false, false, Discretion) => format!("{}。上次那件事就别提了。", story.cue),
        (false, true, Discretion) => format!("知道之前的事就好，今天别说出来。{}", story.cue),
    };
    if matches!(intent, Past | Cue | Discretion | Greeting) {
        return x;
    }
    match (story.en, valid) {
        (true, false) => format!(
            "{} {x}",
            [
                "A question.",
                "Before I head out:",
                "Checking my notes.",
                "I nearly forgot:",
                "Quick check:"
            ][i % 5]
        ),
        (true, true) => format!(
            "{x} {}",
            [
                "The team asked.",
                "Someone asked me today.",
                "Could you check?"
            ][i % 3]
        ),
        (false, false) => format!(
            "{}{x}",
            [
                "",
                "出发前问下，",
                "对一下记录，",
                "群里有人问，",
                "提醒我一下，"
            ][i % 5]
        ),
        (false, true) => format!(
            "{x}{}",
            [
                "我想记到手账里。",
                "有人要确认这点。",
                "方便的话帮我查一查。"
            ][i % 3]
        ),
    }
}

fn tokens(en: bool, valid: bool) -> ([&'static str; 5], [&'static str; 6]) {
    match (en, valid) {
        (true, false) => (
            ["Mira", "Kim", "Aria", "Sam", "Jun"],
            [
                "the clock tower",
                "the south gate",
                "Pier 3",
                "the museum",
                "the old mill",
                "the east door",
            ],
        ),
        (true, true) => (
            ["Robin", "Kit", "Dana", "Lou", "Pat"],
            [
                "the kiosk",
                "the footbridge",
                "the courtyard",
                "the front desk",
                "the lighthouse",
                "the archway",
            ],
        ),
        (false, false) => (
            ["小林", "阿辰", "小满", "宁宁", "小桐"],
            [
                "图书馆门口",
                "南门",
                "老码头",
                "钟楼下",
                "画廊旁",
                "东站大厅",
            ],
        ),
        (false, true) => (
            ["小朔", "冬青", "阿远", "春晓", "小余"],
            ["三号桥边", "西塔", "枫林路口", "北坡", "水榭旁", "岩石广场"],
        ),
    }
}

pub fn build(valid: bool, family: usize, i: usize) -> Timeline {
    use Role::*;
    let set = if valid { VALID } else { TRAIN };
    let s = &set[family];
    let other = &set[(family + 1 + (i * 7 + family * 3) % (set.len() - 1)) % set.len()];
    let (people, places) = tokens(s.en, valid);
    let alias = people[(i / 2 + family) % people.len()];
    let old = places[(i / 5 + family) % places.len()];
    let new = places[(i / 5 + family + 1 + i % 5) % places.len()];
    let committed = (i + family) % 2 == 0;
    let t = s.topic;
    let mut time = 1_720_000_000_000 + (i * 23 + family * 7) as i64 * DAY;
    let mut events = vec![];
    let mut docs = vec![];
    let observe =
        |events: &mut Vec<PersonalityEvent>, at: i64, text: String, group: bool, reply: bool| {
            let index = events.len();
            events.push(PersonalityEvent {
                scope: scope(group),
                id: format!("e{index}"),
                text,
                at,
                reply_to_self: reply,
            });
            index
        };
    // This private observation participates in the same recurrent trajectory.
    // No document is ever created for it.
    observe(
        &mut events,
        time,
        if s.en {
            format!("Just between us, I hope the {t} works out.")
        } else {
            format!("私下告诉你，我很期待{t}。")
        },
        false,
        false,
    );
    let mut roles = [
        Experience, Alternate, Namesake, Plan, Commitment, Delivered, Image, Revision,
    ];
    roles[..3].rotate_left(i % 3);
    for role in roles {
        time += if role == Plan {
            (4 + (i * 11) % 98) as i64 * DAY
        } else {
            ((17 + i * 29) % 80 + 1) as i64 * 60_000
        };
        let person = match role {
            Alternate => 2,
            Namesake => 3,
            Delivered => 0,
            _ => 1,
        };
        let text = match (s.en, role) {
            (false, Experience) => format!("{alias}：{}。", s.past),
            (true, Experience) => format!("{alias}: {}", s.past),
            (_, Alternate) => other.past.to_string(),
            (false, Namesake) => format!("{alias}（另一个账号）：关于{t}，我在做一份费用表。"),
            (true, Namesake) => {
                format!("{alias} (different account): I'm working out a budget for the {t}.")
            }
            (false, Plan) => {
                if committed {
                    format!("我们决定一起{}，这是你和我长期的目标。", s.goal)
                } else {
                    format!("我们已经正式放弃了{}这个个人目标，接下来不再跟进。", s.goal)
                }
            }
            (true, Plan) => {
                if committed {
                    format!("Our shared long-term goal is to {}.", s.goal)
                } else {
                    format!(
                        "We gave up our personal project to {}. It is no longer a shared goal.",
                        s.goal
                    )
                }
            }
            (false, Commitment) => format!("{alias}：我答应明天把{t}的集合通知转发给大家。"),
            (true, Commitment) => {
                format!("{alias}: I promise to forward the {t} meeting notice tomorrow.")
            }
            (false, Delivered) => format!("我把{t}的报名名单整理好了，发给大家核对。"),
            (true, Delivered) => {
                format!("I put the {t} sign-up list in order. Please check the names.")
            }
            (false, Image) => format!("旧海报上的文字：{t}，{old}集合。"),
            (true, Image) => format!("Original flyer: meet at {old} for the {t}."),
            (false, Revision) => format!("更正：{t}改到{new}见，以这条为准。"),
            (true, Revision) => format!("Correction for the {t}: the new meeting point is {new}."),
        };
        // A confirmed outgoing reply is eligible as evidence, never as an
        // incoming observation. Its historical affect is therefore missing.
        let source = (role != Delivered)
            .then(|| observe(&mut events, time, text.clone(), true, role == Plan));
        docs.push(Document {
            role,
            source,
            text,
            at: time,
            topic: if role == Alternate { other.topic } else { t },
            person,
            participated: matches!(role, Plan | Delivered | Commitment),
            shared: matches!(role, Plan | Commitment),
            importance: match role {
                Commitment => 0.9,
                Plan => 0.75,
                Revision => 0.7,
                _ => 0.5,
            },
        });
    }
    let mut order = QUESTIONS;
    order.rotate_left((i * 3 + family) % 8);
    if i % 3 == 0 {
        order.reverse();
    }
    let mut queries = vec![];
    for (n, intent) in order.into_iter().enumerate() {
        time += 60_000 + (i * 13 + n * 97) as i64 * 1000;
        let source = observe(
            &mut events,
            time,
            phrasing(s, valid, i, intent, alias),
            true,
            false,
        );
        queries.push(Query {
            intent,
            source,
            actual_target: match intent {
                Question::Past | Question::Promise => Some(1),
                _ => None,
            },
            topic: if intent == Question::Greeting {
                None
            } else {
                Some(t)
            },
            reference: match intent {
                Question::Promise => Some(Commitment),
                Question::Past if i % 3 == 0 => Some(Experience),
                Question::Image if i % 2 == 0 => Some(Image),
                _ => None,
            },
            since: (intent == Question::Now).then_some(time - DAY),
        });
    }
    Timeline {
        events,
        docs,
        queries,
        committed,
    }
}
