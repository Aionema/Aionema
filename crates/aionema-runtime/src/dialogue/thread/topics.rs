//! Shortlist visible exchanges for the ordinary planner. A suggestion never
//! changes the quote graph or supplies an implicit reply address.
use super::*;
use std::sync::LazyLock;

const SEARCH_LINES: usize = 120;
const MAX_CANDIDATES: usize = 3;
const TEXT_CHARS: usize = 512;

// Exclude conversational scaffolding, including question words. A time,
// greeting or generic follow-up is not in itself a shared subject.
static STOP: LazyLock<BTreeSet<&str>> = LazyLock::new(|| {
    "hi ok no oh do to at am pm if an on by in or we it is as of go up so my he me us be
     the and for with from are was were has have had can could would should shall will may
     did does any all some more else get got let how what where when who why which whose
     about this that these those there here then now still just again also too like want
     you your yours our ours they them their him her she its mine everyone someone
     first last next one today tomorrow yesterday earlier later please thanks thank hello
     hey good morning evening night yes yeah okay sure right know say said tell ask asked
     question answer mean think talk talking continue time day week year hour weekend
     monday tuesday wednesday thursday friday saturday sunday really well great people
     help wow nice amazing cool lovely awesome fine beautiful wonderful much very
     今天 明天 昨天 今晚 明早 早上 晚上 上午 下午 现在 最近 刚才 刚刚 之前 以后 时候 时间
     周末 周一 周二 周三 周四 周五 周六 周日 星期 上周 下周 本周 那天
     你好 您好 大家 早安 晚安 谢谢 哈哈 好好 可以 还是 不是 就是 这个 那个 这些 那些
     什么 怎么 怎样 为什 哪里 哪个 多少 几点 一下 一个 觉得 知道 请问 想问 继续
     然后 需要 问题 还有 这里 那里 这边 那边 刚说 提到 说过 如果 帮忙 一起 可能
     因为 所以 应该 能不 不能 确认 关于 真的 好的 没有 没事 那么 哪儿 如何 多久
     好棒 真棒 真好 不错 太好 太棒 好看 厉害"
        .split_whitespace()
        .collect()
});

fn normalized(text: &str) -> String {
    let mut mention = false;
    text.chars()
        .take(TEXT_CHARS)
        .filter(|&c| {
            mention = matches!(c, '@' | '＠') || (mention && (c.is_alphanumeric() || c == '_'));
            !mention
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}

// Keep Latin words intact even beside Han text. Overlapping Han pairs allow
// matching a name inside a sentence without a segmentation model. Count a
// term once per line, regardless of how often the author repeats it.
fn terms(text: &str) -> BTreeSet<&str> {
    let mut keys: BTreeSet<_> = text
        .split(|c: char| !c.is_alphanumeric() || han(c))
        .filter(|word| word.chars().count() >= 2 && word.chars().any(char::is_alphabetic))
        .filter(|word| {
            !STOP.contains(word)
                && !matches!(word.trim_start_matches(char::is_numeric), "am" | "pm")
        })
        .collect();
    let mut chars = text.char_indices().peekable();
    let mut previous = None;
    while let Some((i, c)) = chars.next() {
        // Consume both characters of a filler. Otherwise 今天去 and 明天去
        // would match on 天去, across the boundary of the time expression.
        if !han(c) {
            previous = None;
        } else if chars.peek().is_some_and(|&(j, d)| {
            STOP.contains(&text[i..j + d.len_utf8()])
                || ("零一二三四五六七八九十两".contains(c) && "时点号分月日".contains(d))
        }) {
            chars.next();
            previous = None;
        } else if "的了吗呢呀啊吧嘛哦我你他她它们这那是有在也和要就都很还".contains(c)
        {
            previous = None;
        } else if let Some(start) = previous.replace(i) {
            keys.insert(&text[start..i + c.len_utf8()]);
        }
    }
    keys
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Cue {
    Own,
    Continue,
    Vague,
}

fn cue(text: &str) -> Option<Cue> {
    let short: String = text.chars().filter(|c| c.is_alphanumeric()).collect();
    let stem = short.trim_end_matches(['呢', '啊', '吧', '呀', '吗']);
    let contains = |phrases: &[&str]| phrases.iter().any(|s| short.contains(s));
    if "我刚说 我刚才说 我刚才提 我刚刚说 我之前说 我说的那个 我刚才那个 我的那个
        myearlier myprevious mylastquestion whataboutmine whataboutmyquestion"
        .split_whitespace()
        .any(|marker| short.contains(marker))
    {
        return Some(Cue::Own);
    }
    if "继续 继续说 继续讲 接着说 接着 然后 再说说 展开讲讲
        goon continue andthen tellmemore whatnext whatsnext"
        .split_whitespace()
        .any(|marker| stem == marker)
    {
        return Some(Cue::Continue);
    }
    // A reference plus an interrogative can be useful without any shared
    // vocabulary. Preserve alternatives rather than binding it to a speaker.
    let words = |list: &[&str]| {
        text.split(|c: char| !c.is_alphabetic())
            .any(|w| list.contains(&w))
    };
    let pointer = contains(&[
        "那里", "这里", "那边", "这边", "那个", "这个", "刚才", "刚刚",
    ]) || words(&["there", "it", "that", "this", "those", "these", "them"]);
    let wh = contains(&[
        "什么", "怎么", "怎样", "多少", "几", "哪", "谁", "多久", "如何", "多远",
    ]) || words(&["what", "how", "why", "where", "which", "who", "when"]);
    let first = text
        .split(|c: char| !c.is_alphabetic())
        .find(|s| !s.is_empty());
    let pronoun = short.starts_with(['它', '他', '她'])
        || matches!(first, Some("it" | "they" | "he" | "she"));
    let vague = matches!(
        stem,
        "那个" | "这个" | "哪个" | "哪一个" | "whichone" | "thatone"
    ) || (wh && short.starts_with(['那', '这', '它']))
        || (pointer && (wh || text.contains(['?', '？']) || short.ends_with(['呢', '吗'])))
        || (pronoun && (short.ends_with('呢') || !terms(text).is_empty()));
    vague.then_some(Cue::Vague)
}

// Equal or nearly equal support is deliberately left to the planner. For
// a multi-term query, a lone hit across many roots is too broad to narrow
// the normal window. Recency only determines presentation order on ties.
fn strongest(mut ranked: Vec<(usize, usize)>, query_size: usize) -> Vec<usize> {
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    let Some(&(best, _)) = ranked.first() else {
        return vec![];
    };
    if best == 1 && query_size > 1 && ranked.len() > MAX_CANDIDATES {
        return vec![];
    }
    ranked
        .into_iter()
        .take_while(|(score, _)| score * 5 >= best * 4)
        .take(MAX_CANDIDATES)
        .map(|(_, index)| index)
        .collect()
}

impl Transcript<'_> {
    /// An explicit root and its answers compete for one slot. A previously
    /// selected continuation shares that slot while its parent is visible.
    fn topic_root(&self, index: usize) -> usize {
        let mut root = self.lines[index].root;
        for _ in 0..SEARCH_LINES {
            let Some(parent) = self.lines[root]
                .inferred_parent
                .filter(|&p| self.lines[p].usable)
            else {
                break;
            };
            root = self.lines[parent].root;
        }
        root
    }

    fn shortlist(&self, question: &Event) -> (TopicBasis, Vec<usize>) {
        let text = normalized(&question.text);
        let mut keys = terms(&text);
        let cue = cue(&text);
        let visible = self
            .lines
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, row)| row.usable && row.event.scope == question.scope)
            .take(SEARCH_LINES);
        // Names may exclude a salutation from the query, never supply a
        // match. Speaker continuity below uses the account identifier.
        let names = visible
            .clone()
            .filter_map(|(_, row)| match &row.event.kind {
                EventKind::Message { display, .. } if row.answer.is_none() => Some(display),
                _ => None,
            });
        for name in std::iter::once(&self.subject.birth.profile.name).chain(names) {
            if keys.is_empty() {
                break;
            }
            let name = normalized(name);
            if !name.is_empty() && text.contains(&name) {
                for key in terms(&name) {
                    keys.remove(key);
                }
            }
        }
        if keys.is_empty() && cue.is_none() {
            return (TopicBasis::Terms, vec![]);
        }

        let mut hits = BTreeMap::<usize, (usize, usize)>::new();
        let mut own = None;
        let mut recent = Vec::new();
        let mut seen = BTreeSet::new();
        for (age, (index, row)) in visible.enumerate() {
            let body = normalized(match row.answer {
                Some(choice) => choice.message().expect("delivered answer"),
                None => &row.event.text,
            });
            let words = terms(&body);
            if words.is_empty() && row.inferred_parent.is_none() {
                continue;
            }
            let score = keys.intersection(&words).count();
            if score > 0 {
                let best = hits.entry(self.topic_root(index)).or_insert((score, index));
                // Prefer a member's original over a verbatim echo.
                if score > best.0
                    || (score == best.0
                        && row.answer.is_none()
                        && self.lines[best.1].event.id == row.event.id)
                {
                    *best = (score, index);
                }
            }
            if cue.is_some() && row.answer.is_none() {
                if row.event.speaker == question.speaker {
                    own.get_or_insert(index);
                }
                if age < self.history_limit
                    && recent.len() < MAX_CANDIDATES
                    && seen.insert(self.topic_root(index))
                {
                    recent.push(index);
                }
            }
        }
        // A more verbose restatement can outrank the original definition.
        // When every recent exchange independently matches the input and
        // all the best matches are already visible, there is no interruption
        // to filter. Preserve the recent wording and normal history budget.
        let recent_window = self
            .lines
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, row)| row.usable)
            .take(self.history_limit);
        let uninterrupted = hits.len() > 1
            && recent_window
                .clone()
                .all(|(i, _)| hits.contains_key(&self.topic_root(i)));
        let indices = strongest(hits.into_values().collect(), keys.len());
        if uninterrupted
            && indices.len() == 1
            && recent_window.clone().any(|(i, _)| i == indices[0])
        {
            return (TopicBasis::Terms, vec![]);
        }
        if !indices.is_empty() {
            return (TopicBasis::Terms, indices);
        }
        match (cue, own) {
            (Some(Cue::Own | Cue::Continue), Some(index)) => (TopicBasis::Speaker, vec![index]),
            (Some(Cue::Own), None) => (TopicBasis::Speaker, vec![]),
            (Some(Cue::Vague), Some(index)) => {
                // Keep the author's own exchange among the possibilities,
                // even when several other participants have interjected.
                let root = self.topic_root(index);
                recent.retain(|&i| self.topic_root(i) != root);
                recent.truncate(MAX_CANDIDATES - 1);
                recent.push(index);
                recent.sort_unstable_by(|a, b| b.cmp(a));
                (TopicBasis::Recent, recent)
            }
            _ => (TopicBasis::Recent, recent),
        }
    }

    pub(crate) fn inferred_context(
        &self,
        question: &Event,
    ) -> Option<(Vec<DialogueLine>, TopicView)> {
        if self.history_limit == 0 {
            return None;
        }
        let (basis, indices) = self.shortlist(question);
        // Never narrow an ambiguous choice to a single suggestion just to fit.
        if indices.len() > self.history_limit {
            return None;
        }
        let resolution = match indices.len() {
            0 => return None,
            1 => TopicResolution::Suggested,
            _ => TopicResolution::Ambiguous,
        };
        let candidates = indices
            .iter()
            .map(|&anchor| {
                let line = &self.lines[anchor];
                TopicCandidate {
                    anchor: LineRef {
                        event: line.event.id.clone(),
                        from_subject: line.answer.is_some(),
                    },
                    basis,
                }
            })
            .collect();
        let (history, _) = self.topic_window(&indices);
        Some((
            history,
            TopicView {
                resolution,
                candidates,
            },
        ))
    }

    pub(crate) fn has_topic(&self, id: &str) -> bool {
        self.find(id, false)
            .is_some_and(|i| self.lines[i].topic.is_some())
    }

    /// A deferred turn may use the exchange the planner actually picked.
    /// It must not choose again from an unresolved set on a timer.
    pub(crate) fn selected_follow_up(&self, id: &str) -> Option<(Vec<DialogueLine>, bool)> {
        let index = self.find(id, false)?;
        self.lines[index].inferred_parent?;
        Some(self.topic_window(&[index]))
    }

    fn topic_window(&self, indices: &[usize]) -> (Vec<DialogueLine>, bool) {
        // Split the budget before following ancestry. Side branches of a
        // shared quote are not evidence that the author meant that branch.
        let mut selected = BTreeSet::new();
        let mut truncated = false;
        let budget = self.history_limit / indices.len();
        for &anchor in indices {
            let limit = selected.len() + budget;
            let mut cursor = Some(anchor);
            while let Some(i) = cursor {
                let row = &self.lines[i];
                if selected.len() == limit {
                    truncated = true;
                    break;
                }
                if !row.usable || !selected.insert(i) {
                    break;
                }
                if row.answer.is_none() && selected.len() < limit {
                    if let Some(reply) = self.find(&row.event.id, true) {
                        selected.insert(reply);
                    }
                }
                cursor = row.parent.or(row.inferred_parent);
            }
        }
        let history = selected
            .iter()
            .map(|&i| self.line(i, Some(&selected)))
            .collect();
        (history, truncated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_han_and_whole_words_exclude_time_mentions_and_fillers() {
        let line = normalized("@Sam 你好！明天下午三点，去看Orion星图，ORION 123？");
        let keys = terms(&line);
        assert!(keys.contains("orion") && keys.contains("星图"));
        assert_eq!(keys.iter().filter(|&&key| key == "orion").count(), 1);
        assert!(terms(&normalized("Hello @Sam, thanks! 3pm 123")).is_empty());
        assert!(terms("今天去滑雪吗").is_disjoint(&terms("明天去游泳吗")));
        assert!(terms("a 2 天").is_empty());
        assert!(terms(&normalized(&format!("{} nebula", " ".repeat(TEXT_CHARS)))).is_empty());
    }

    #[test]
    fn continuation_differs_from_an_open_reference_or_new_subject() {
        assert_eq!(cue("我刚才说的那个呢？"), Some(Cue::Own));
        assert_eq!(cue(&normalized("Tell me more.")), Some(Cue::Continue));
        for request in [
            "那什么时候开门？",
            "那要带什么？",
            "How do we get there?",
            "Which one?",
            "它今天不吃饭了",
            "It stopped eating.",
        ] {
            assert_eq!(cue(&normalized(request)), Some(Cue::Vague));
        }
        for unrelated in [
            "我之前去游泳了",
            "那",
            "明天几点吃饭？",
            "Thanks!",
            "Weather today?",
            "It is great!",
            "它真棒！",
        ] {
            assert_eq!(cue(&normalized(unrelated)), None);
        }
    }

    #[test]
    fn comparable_roots_share_slots_and_common_hits_do_not_force_a_match() {
        assert_eq!(strongest(vec![(3, 5), (1, 8)], 3), [5]);
        assert_eq!(strongest(vec![(5, 1), (4, 3), (2, 8)], 5), [1, 3]);
        let repeated = vec![(1, 2), (1, 5), (1, 4), (1, 1)];
        assert_eq!(strongest(repeated.clone(), 1), [5, 4, 2]);
        assert!(strongest(repeated, 4).is_empty());
    }
}
