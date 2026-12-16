//! Original counterfactuals. A visible decision criterion changes between
//! branches. Neither a model score nor a completed future action supplies p.
use super::*;

const PROJECTS: [(&str, &str); 20] = [
    ("旧街口述史", "oral history interviews"),
    ("社区修补会", "community repair workshop"),
    ("植物交换日", "plant exchange"),
    ("亲子读书会", "family reading circle"),
    ("候鸟观测分享", "birdwatching talk"),
    ("青年戏剧排练", "youth theatre rehearsal"),
    ("城市无障碍地图", "accessible city mapping"),
    ("民间故事夜", "folklore evening"),
    ("河道志愿培训", "river volunteer training"),
    ("旧照片修复", "photo restoration"),
    ("儿童木偶剧", "puppet show"),
    ("短片放映", "short film screening"),
    ("桥梁模型展", "model bridge exhibit"),
    ("编织小组", "weaving circle"),
    ("天文社讲座", "astronomy club talk"),
    ("双语导览培训", "bilingual guide training"),
    ("旧书交换会", "book exchange"),
    ("诗歌朗读", "poetry reading"),
    ("街舞排练", "dance rehearsal"),
    ("公园摄影课", "park photography class"),
];
// A project has its own setting and recurring work. Keep these substantive
// facts in both languages and vary dates and priorities within each family.
const SETTINGS: [(&str, &str, &str, &str); 20] = [
    (
        "墨湾",
        "Inkwater",
        "整理老住户录音",
        "catalogued recordings of former residents",
    ),
    (
        "风铃山",
        "Bellmont",
        "归还缝纫工具",
        "returned the sewing equipment",
    ),
    ("石榴镇", "Garnet", "核对种子袋", "checked the seed packets"),
    (
        "月海",
        "Moonhaven",
        "收齐借出的绘本",
        "collected the borrowed picture books",
    ),
    (
        "双鹭港",
        "Heron Bay",
        "汇总水鸟观测表",
        "compiled the waterbird survey sheets",
    ),
    (
        "木棉谷",
        "Cottonwood",
        "拆下舞台布景",
        "dismantled the stage scenery",
    ),
    (
        "西桥巷",
        "Westbridge",
        "复核人行道宽度",
        "verified the sidewalk widths",
    ),
    (
        "蓝灯街",
        "Blue Lantern",
        "归档当地传说",
        "archived local legends",
    ),
    (
        "溪畔",
        "Creekside",
        "登记志愿者名单",
        "registered the volunteers",
    ),
    (
        "荷塘",
        "Lotus Pond",
        "检查底片扫描质量",
        "checked the film scans",
    ),
    (
        "南松林",
        "Pinehurst",
        "收好操纵杆",
        "packed the puppet control rods",
    ),
    (
        "金麦城",
        "Goldenfield",
        "校对影片字幕",
        "proofread the subtitles",
    ),
    (
        "晨光湖",
        "Dawn Lake",
        "检查桥面承重",
        "checked the deck load",
    ),
    (
        "松露村",
        "Truffle Hill",
        "整理毛线样本",
        "sorted the yarn samples",
    ),
    (
        "山雀岭",
        "Finch Ridge",
        "调整望远镜",
        "aligned the telescope",
    ),
    (
        "石兰岛",
        "Orchid Isle",
        "试走导览路线",
        "walked the proposed tour route",
    ),
    (
        "临海",
        "Seaford",
        "清点余下的旧书",
        "counted unswapped books",
    ),
    (
        "云梯镇",
        "Cloudgate",
        "排定朗诵顺序",
        "finalised the reading order",
    ),
    (
        "青苔巷",
        "Moss Lane",
        "核对伴奏节奏",
        "checked the backing track tempo",
    ),
    (
        "琉璃湾",
        "Glasswater",
        "测试镜头焦距",
        "tested the camera lenses",
    ),
];
const NEEDS: [(&str, &str); 9] = [
    ("手语翻译", "sign language interpreters"),
    ("便携投影仪", "a portable projector"),
    ("带扶手的坡道", "a ramp with handrails"),
    ("可移动隔音屏", "acoustic panels"),
    ("足够的儿童座椅", "child seats for everyone"),
    ("循环接驳车", "a shuttle service"),
    ("可上锁的储物柜", "secure lockers"),
    ("盲文标识", "Braille signs"),
    ("带轮展示架", "mobile display racks"),
];
const PLACES: [(&str, &str); 12] = [
    ("雨港图书馆", "Rainport Library"),
    ("晴川小学", "Brook School"),
    ("青山文化宫", "Hillside Arts Centre"),
    ("临河礼堂", "Riverside Hall"),
    ("流沙工坊", "Dune Workshop"),
    ("白石广场", "Limestone Square"),
    ("北岸展馆", "North Quay Pavilion"),
    ("夏木剧院", "Summerwood Theatre"),
    ("槐树社区中心", "Acacia Centre"),
    ("南桥博物馆", "Southbridge Museum"),
    ("水车公园", "Millwheel Park"),
    ("红松画廊", "Red Pine Gallery"),
];

pub(super) fn template(group: &Group) -> Option<usize> {
    if group.source_id != "original-v1" {
        return None;
    }
    Some(
        group
            .family_id
            .strip_prefix("story-")?
            .parse::<usize>()
            .ok()?
            % PROJECTS.len(),
    )
}

fn choose(seed: usize, tag: &str) -> usize {
    let digest = Sha256::digest(format!("set-source-v1/{seed}/{tag}").as_bytes());
    u32::from_le_bytes(digest[..4].try_into().unwrap()) as usize
}

pub(super) fn generate(count: usize, batch: &mut Batch) -> Result<()> {
    for index in 0..count {
        let en = choose(index, "language") % 2 == 1;
        let pick = |(zh, english)| if en { english } else { zh };
        let template = index % PROJECTS.len();
        let topic = pick(PROJECTS[template]);
        let (region_zh, region_en, action_zh, action_en) = SETTINGS[template];
        let region = pick((region_zh, region_en));
        let day = 1 + index / PROJECTS.len() % 28;
        let month = 1 + index / PROJECTS.len() / 28 % 12;
        let project = if en {
            format!("{topic} scheduled for 2026-{month:02}-{day:02}")
        } else {
            format!("2026年{month}月{day}日的{topic}")
        };
        let project = project.as_str();
        let k = index / PROJECTS.len();
        let a = (k + index % PROJECTS.len()) % NEEDS.len();
        let b = (a + 1 + k / NEEDS.len() % (NEEDS.len() - 1)) % NEEDS.len();
        let first = pick(NEEDS[a]);
        let second = pick(NEEDS[b]);
        let offset = choose(index, "hall") % PLACES.len();
        let sites = PLACES.map(|pair| {
            if en {
                format!("{} in {region}", pick(pair))
            } else {
                format!("{region}{}", pick(pair))
            }
        });
        let place = |i: usize| sites[(offset + i) % sites.len()].as_str();
        let (old, left, right) = (place(0), place(1), place(2));
        let family = format!("story-{index}");
        let mut events = vec![];
        let mut edges = vec![];
        let start = 1_735_689_600_000_i64 + (index as i64 % 365) * 86_400_000;
        let at = |i: usize| start + i as i64 * 1_800_000;
        let observation = |i: usize, text: String, entity: &str, candidate: bool| Event {
            id: format!("{family}-e{i}"),
            revision: 1,
            at: at(i),
            speaker: format!("speaker-{}", i % 4),
            text,
            source_ref: format!("{family}/events/{i}"),
            entities: vec![entity.into()],
            episode: Some(family.clone()),
            fact: None,
            goal: None,
            candidate,
        };
        // A superseded announcement stays in the prefix for replay only.
        let mut previous = observation(
            1,
            if en {
                format!("We pencilled in {old} for the {project}.")
            } else {
                format!("{project}原定在{old}举行。")
            },
            old,
            false,
        );
        previous.goal = Some(project.into());
        previous.fact = Some(format!("{family}-site"));
        events.push(previous);
        let mut options = vec![];
        for (site, need) in [(left, first), (right, second)] {
            let text = if en {
                format!("{site} confirmed they can provide {need} for the {project}.")
            } else {
                format!("{site}确认，{project}期间能提供{need}。")
            };
            options.push((site, text));
        }
        let reversed = choose(index, "order") % 2 == 0;
        if reversed {
            options.reverse();
        }
        let x = if reversed { 3 } else { 2 };
        let y = 5 - x;
        for (site, text) in options {
            let mut item = observation(events.len() + 1, text, site, true);
            item.goal = Some(project.into());
            item.entities.push(project.into());
            if site == left {
                item.fact = Some(format!("{family}-site"));
                item.revision = 2;
                item.text = if en {
                    format!("Correction: {old} cancelled. {}", item.text)
                } else {
                    format!("更正，{old}取消了。{}", item.text)
                };
            }
            events.push(item);
        }
        let id = |i| format!("{family}-e{i}");
        edges.push(Edge {
            src: id(x),
            dst: id(1),
            kind: "revises".into(),
            at: at(x),
            evidence_refs: vec![id(x)],
        });
        let mut duplicate = observation(
            4,
            if en {
                format!("Our coordinator repeated that {left} has {first} for the {project}.")
            } else {
                format!("协调员转述，{project}期间{left}那边有{first}。")
            },
            left,
            true,
        );
        duplicate.goal = Some(project.into());
        duplicate.entities.push(project.into());
        events.push(duplicate);
        edges.push(Edge {
            src: id(4),
            dst: id(x),
            kind: "quotes".into(),
            at: at(4),
            evidence_refs: vec![id(4), id(x)],
        });
        let target = [4, 12, 24, 40][choose(index, "size") % 4];
        while events.len() <= target {
            let j = events.len();
            let site = place(j % 9 + 3);
            let month = 1 + j % 12;
            let day = 1 + (index + j) % 28;
            let text = if en {
                format!("On 2024-{month:02}-{day:02}, we {action_en} at {site}.")
            } else {
                format!("2024年{month}月{day}日，我们在{site}{action_zh}。")
            };
            let mut item = observation(j + 1, text, site, true);
            item.episode = Some(format!("{family}-past-{j}"));
            if j == 4 {
                // A same-project distraction prevents the goal marker from
                // being a copy of the utility target.
                item.text = if en {
                    format!("Volunteers at {site} signed off the minutes for the {project}.")
                } else {
                    format!("{site}的志愿者确认了{project}的会议记录。")
                };
                item.goal = Some(project.into());
                item.entities.push(project.into());
                item.episode = Some(family.clone());
            }
            // Only independent observations move. The revision always
            // follows the first announcement and precedes its quotation.
            let position = 1 + choose(index * 64 + j, "position") % events.len();
            events.insert(position, item);
        }
        for (i, event) in events.iter_mut().enumerate() {
            event.at = at(i + 1);
        }
        for edge in &mut edges {
            edge.at = events
                .iter()
                .find(|e| e.id == edge.src)
                .expect("fixed timeline edge")
                .at;
        }
        let question = match (index % PROJECTS.len(), en) {
            (2, true) => format!(
                "For the {project}, compare the services promised by the two venues still available."
            ),
            (2, false) => format!("为{project}比较一下还可用的两处各承诺了哪些服务。"),
            (4 | 8, true) => {
                format!("For the {project}, remind me of both venues and what they offered.")
            }
            (4 | 8, false) => format!("{project}最后考虑的两家场地和各自提供的东西还记得吗？"),
            (6, true) => {
                format!("Which two places could host the {project} and what does each provide?")
            }
            (6, false) => format!("还有哪两个地方能办{project}，各自的配套设施或服务是哪些？"),
            (_, true) => {
                format!("What can each of the two remaining sites provide for the {project}?")
            }
            (_, false) => format!("{project}现在剩下的两个场地各能提供什么？"),
        };
        let mut group = Group {
            schema: 1,
            group_id: String::new(),
            family_id: family.clone(),
            source_id: "original-v1".into(),
            split: String::new(),
            language: if en { "en" } else { "zh" }.into(),
            purpose: "explicit".into(),
            scope: family.clone(),
            permission: "local_training".into(),
            pair_id: Some(format!("{family}-pair")),
            watermark: at(events.len() + 1),
            clock: "synthetic_ms".into(),
            budget: 768,
            max_items: 4,
            query: question,
            query_entities: vec![project.into()],
            query_ref: format!("{family}/queries/sites"),
            events,
            relations: edges,
            supervision: Supervision::default(),
        };
        for (branch, need) in [first, second].into_iter().enumerate() {
            let mut goal = observation(
                0,
                if en {
                    format!("For our {project}, my first priority is {need}.")
                } else {
                    format!("这次{project}，我最在意的是{need}。")
                },
                project,
                false,
            );
            goal.id = format!("{family}-goal-{branch}");
            goal.source_ref = format!("{family}/history/{branch}");
            goal.goal = Some(project.into());
            group.group_id = format!("{family}-branch-{branch}");
            group.events.insert(0, goal);
            let mut s = Supervision {
                slots: vec![vec![id(x), id(4)], vec![id(y)]],
                acceptable: vec![vec![id(x), id(y)], vec![id(4), id(y)]],
                duplicates: vec![vec![id(x), id(4)]],
                outcome: "answerable".into(),
                origin: "synthetic_world".into(),
                ..Supervision::default()
            };
            for event in group.events.iter().filter(|e| e.candidate) {
                let left_side = event.id == id(x) || event.id == id(4);
                let related = left_side || event.id == id(y);
                let positive = Some(if related { 1. } else { 0. });
                let mut label =
                    Label::from_values([positive, positive, None, None], "synthetic_world", 1.);
                if !related && event.goal.is_some() {
                    label.r = Some(0.5);
                }
                if related {
                    label.p = Some(if left_side == (branch == 0) { 1. } else { 0. });
                    label.origins[3] = Some("controlled_goal".into());
                    label.weights[3] = 0.5;
                }
                s.labels.insert(event.id.clone(), label);
            }
            group.supervision = s;
            batch.add(group.clone())?;
            group.events.remove(0);
        }
        group.group_id = format!("{family}-empty");
        group.pair_id = None;
        group.query_ref = format!("{family}/queries/absent");
        group.query = if en {
            format!("Who designed the {project} poster?")
        } else {
            format!("{project}的海报是谁设计的？")
        };
        // Include both truly empty and non-empty irrelevant pools.
        if index % 16 < 2 {
            for event in &mut group.events {
                event.candidate = index % 16 == 1 && event.id == id(y);
            }
        }
        let mut stop = Supervision {
            outcome: "no_recall".into(),
            origin: "synthetic_world".into(),
            ..Supervision::default()
        };
        for event in group.events.iter().filter(|e| e.candidate) {
            stop.labels.insert(
                event.id.clone(),
                Label::from_values([Some(0.), Some(0.), None, None], "synthetic_world", 1.),
            );
        }
        group.supervision = stop;
        batch.add(group)?;
    }
    Ok(())
}
