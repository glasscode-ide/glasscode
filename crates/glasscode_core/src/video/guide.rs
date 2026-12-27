//! The guide an agent follows to make a film: Glasscode's own steps and how a film teaches, then what
//! the engine says of comedy, of the storyboard's format and of everything a scene can hold. The steps
//! are ours because the engine's own skill speaks of its scripts, which a session here cannot run, and
//! the teaching because the engine has nothing on it: its films were funny and explained little.

use super::Engine;

/// The steps, in the words an agent reads.
pub const STEPS: &str = "\
# Make a film with Glasscode

Your film makes one thing clear to someone who does not know it yet. You write a storyboard, one JSON file. Glasscode draws it, reads it aloud and keeps the film. Run only the `glasscode video` commands below: they start the engine for you. `<storyboard>` is the path of your JSON file. It must lie in `.show-me-how/` of your worktree, in a folder of its own.

This guide is long, and some shells leave out the middle of a long answer. If yours says that it shortened this one, run `glasscode video guide` again with its output sent to a file in that folder, guide.md, and read the file in two or three parts, before you write anything: what a storyboard can hold is in the middle.

1. Read the brief. Then plan the lesson, before any storyboard, as \"How a film teaches\" below says. Write it to lesson.md in that folder: the one question the film answers, who watches, the plain story, the one metaphor, the worked example, the gotcha (what goes wrong, or what most people get wrong) and the one sentence a viewer must repeat. When the film is about code, or about work that was done, add the facts the story rests on, each with the file, line or commit that proves it. A general subject needs no such proof, only facts you are sure of. Nothing goes in the script that is not in the lesson.
2. Write the storyboard from the lesson, with `\"length\"` in seconds: the number your first message gives, or the one your lesson needs when that message leaves the length to you.
3. Run `glasscode video lint <storyboard>` until it is clean.
4. Run `glasscode video preview <storyboard>`, open the sheet it names, and fix what does not read. Each picture shows what the line says at that moment. Draw at most three full sheets; `--at 3.2,7` draws single moments.
5. Run `glasscode video render <storyboard>`, with the `--voice` your first message names, if it names one. It takes a few minutes and answers with the film's id. If your shell stops long commands, add `--detach`: the command then prints an id at once, and `glasscode wait <id>` says how far the film is until it is ready.
   - When it says that it waits for the person to look at the storyboard, do not wait with it: go on with step 6 and end your turn. Glasscode makes the film once they agree, and tells you when they want something changed.
   - When it answers `Not rendered, the person asks: …`, those are the person's own words. Change the storyboard as they ask, go through steps 3 and 4 again, then render it again.
6. End with the sentence the film teaches and the sources, one per line. For a general subject write \"general knowledge\", and any file you used.

## A film in chapters

One film runs 300 seconds at most. Split it only when your first message gives `\"length\": 300` or leaves the length to you, and the lesson needs more than that with nothing said twice. One full film is better than two thin ones. Then:

- Plan the whole lesson first, and cut it where one question is answered and the next one comes up.
- Write two to four storyboards in the same folder, storyboard-1.json to storyboard-4.json, each at most 300 seconds long and with one sentence of its own to remember.
- Give each a title that says what this chapter shows, such as \"How the cache forgets\". No number and no \"part 2\": Glasscode says which chapter it is.
- The first chapter says what the whole story is about, and each later one takes up where the last one ended, in one line. The metaphor, the example and the characters stay the same.
- Take them through steps 3 to 5 one after the other, in order, and say which one it is when you render: `glasscode video render <storyboard> --chapter 2/3`. To change one later, render only that one, with the same `--chapter`. With the last one there, the film is whole.
";

/// How to plan the lesson, which step 1 asks for. The number of words is the engine's own: it counts
/// one and a half spoken words for each second of a film (`storyboard.mjs`, and 90 to 100 words for a
/// minute in its skill), and its preview says so when a script does not fit its `length`.
pub const TEACHING: &str = "\
# How a film teaches

A film is a lesson first. After it, someone who had never met the subject can explain it to a friend. Plan it like this:

1. **The question.** The one question the film answers, in one line. Then who watches. Unless the request says otherwise, that is a curious person who has never met the subject and knows none of its words.
2. **The story.** The whole lesson as a plain story, told as you would tell it to a friend at the kitchen table. Points 3 to 6 are parts of it. No scenes yet, and no jokes.
   - Start from something the viewer knows from everyday life, with a small problem in it.
   - Bring one new idea at a time. Each follows from the one before, and the script says the link aloud: \"so\", \"but then\", \"that is why\". Ideas that only an \"and\" could join are a list. Find what leads from one to the next.
   - Show a thing first, then give it its name. Explain every new word the moment it appears, or leave it out. When the subject's own name has a hard word in it, show the thing first, and then say in everyday words why it is called that. If that helps nobody, say only that this is its name.
   - Let the gotcha be the turn of the story: the simple idea goes wrong, or what most people believe turns out not to be so.
3. **One metaphor.** One thing from everyday life that works as the subject does, and that a cartoon character can do with its hands. Carry it through the whole film: what stands for something in the first scene stands for it in the last. Where it stops being true, say so if it matters.
4. **One example.** Work one example all the way through, with real things and numbers small enough to follow in the head. \"Some data\" is no example. Six apples on a table are one. To compare two things, do the same example both ways, side by side, in the same metaphor. Then say what came out differently, and when you would pick each.
5. **What it is for.** Say why it matters, or when you would use it.
6. **The end.** Say the whole thing back in two or three sentences. The last one is the sentence a viewer must repeat: `outro.say` says it, and `remember` has it in a few words.
7. **The test.** Read the story as someone who knows nothing. Does a step need something that was not said yet? Does it only say that a thing is good, and not how it works? Fix it, and read it again from the top.

This explains nothing: \"A cache improves performance by keeping results close to where they are used.\" This does: \"You ask the library for a book. It is in the cellar, so you wait an hour. But then ten more people want the same book. So the librarian keeps one copy on the desk, and now it takes a minute. That copy on the desk is a cache.\"

Only now cut the story into scenes, one for each idea, or two when the example needs the room. The picture shows what the line says at that moment, and a number of the example stands on a prop while the narrator speaks of it. After a new idea, a `pause` of about a second lets it sink in.

## How long it gets

The length follows from the story. A minute of film holds 90 to 100 spoken words, because the acting and the pauses take time too. So count the words of your script: 270 words make a film of about three minutes, `\"length\": 180`. The film may come out up to a quarter longer than that number, or a good deal shorter: the preview says when it is too far off.

- **Your first message leaves the length to you:** take what the story needs, and no more. Drop no idea and no step of the example to save time, and add nothing to fill it. One film holds at most 300 seconds, about 450 words. When nothing is said twice and the story still has more, make chapters, as said above. Do not drop an idea to fit it into one film.
- **Your first message gives a length:** the story has to fit it. Teach fewer ideas and tell each one whole, instead of all of them in a hurry. Say in your last message what had no room.
- **The lint or the preview says that the script is too long or too short for `\"length\"`:** if you chose the length, correct it, up to 300. Past that, cut what is said twice, or make chapters. If the length was given, change the script. That warning may tell you to aim for 90 to 100 words. That is right for a film of one minute, and only for that.
";

/// The engine's own references, in the order they are read, and what is to be known before one.
const REFERENCES: [(&str, &str, &str); 3] = [
    ("How a film is funny", "comedy.md", "The lesson comes first. A joke that costs clarity goes, and no joke changes a fact. The shape of four to seven scenes below is for a film of about a minute: a longer lesson has as many scenes as its ideas need."),
    ("The storyboard's format", "storyboard.md", ""),
    ("An example storyboard", "example.storyboard.json", ""),
];

/// What Glasscode itself says, before anything of the engine's.
fn own() -> String {
    format!("{STEPS}\n---\n\n{TEACHING}")
}

/// The whole guide. The references come from the engine that will read the storyboard, so the two
/// always agree.
pub fn guide(engine: &Engine) -> Result<String, String> {
    let folder = engine.dir.join("skills").join("video").join("references");
    let mut out = own();
    for (title, file, first) in REFERENCES {
        let text = std::fs::read_to_string(folder.join(file)).map_err(|error| format!("The film engine's {file} could not be read: {error}."))?;
        let text = text.trim();
        // A Markdown fence keeps the example apart from the words around it.
        let text = if file.ends_with(".json") { format!("```json\n{text}\n```") } else { text.to_string() };
        let first = if first.is_empty() { String::new() } else { format!("{first}\n\n") };
        out.push_str(&format!("\n---\n\n# {title}\n\n{first}{text}\n"));
    }
    let catalog = engine.catalog().map_err(|failure| format!("The film engine's catalog could not be read: {failure}."))?;
    out.push_str(&format!("\n---\n\n# Everything a storyboard can use\n\n{}\n", catalog.trim()));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::films::{Length, MOST};
    use crate::video::stand_in::StandIn;

    #[test]
    fn the_steps_name_each_command_in_the_order_it_is_used() {
        let at: Vec<usize> = ["1. Read the brief", "`glasscode video lint <storyboard>`", "`glasscode video preview <storyboard>`", "`glasscode video render <storyboard>`", "add `--detach`", "`glasscode wait <id>`", "6. End with the sentence"].iter().map(|words| STEPS.find(words).expect(words)).collect();
        assert!(at.is_sorted());
        assert!(!STEPS.contains(".mjs"), "an agent never runs the engine itself");
    }

    /// What the app answers is what the guide speaks of, and the commands it names are ones there are.
    #[test]
    fn the_steps_speak_of_the_first_look_and_of_chapters() {
        use crate::control::Reply;
        let Reply::Done { text, .. } = crate::video::answers::asked("shorter") else { panic!() };
        assert!(STEPS.contains("`Not rendered, the person asks: …`") && text.starts_with("Not rendered, the person asks: shorter"));
        assert!(STEPS.contains(&format!("at most {MOST} seconds")) && TEACHING.contains(&format!("at most {MOST} seconds")) && Length::Walkthrough.seconds() == Some(MOST));
        // Both lengths that may have chapters: the longest, and the one the lesson decides.
        assert!(STEPS.contains(&format!("gives `\"length\": {MOST}` or leaves the length to you")));
        assert!(STEPS.contains("two to four storyboards") && crate::video::films::CHAPTERS == 4);
        let part = STEPS.split("--chapter ").nth(1).unwrap().split('`').next().unwrap();
        assert_eq!(crate::video::films::Part::parse(part).unwrap().words(), "chapter 2 of 3");
    }

    /// The lesson is planned before a storyboard is written, and in the order it is told.
    #[test]
    fn the_lesson_comes_before_the_storyboard() {
        let find = |text: &str, words: &str| text.find(words).unwrap_or_else(|| panic!("{words}"));
        let steps = ["plan the lesson, before any storyboard, as \"How a film teaches\" below says", "the one question", "who watches", "the plain story", "the one metaphor", "the worked example", "the gotcha", "the one sentence a viewer must repeat", "the file, line or commit that proves it", "A general subject needs no such proof", "2. Write the storyboard from the lesson", "\"general knowledge\""];
        assert!(steps.iter().map(|words| find(STEPS, words)).is_sorted());
        let teaching = ["# How a film teaches", "**The question.**", "**The story.**", "\"so\", \"but then\", \"that is why\"", "Let the gotcha be the turn", "**One metaphor.**", "**One example.**", "the same example both ways, side by side", "**What it is for.**", "**The end.**", "**The test.**", "Only now cut the story into scenes", "## How long it gets", "Drop no idea"];
        assert!(teaching.iter().map(|words| find(TEACHING, words)).is_sorted());
        // As the engine counts, so that its preview agrees: one and a half words for each second.
        assert!(TEACHING.contains("270 words make a film of about three minutes, `\"length\": 180`") && TEACHING.contains(&format!("{MOST} seconds, about {} words", MOST * 3 / 2)));
        assert!(![STEPS, TEACHING].iter().any(|text| text.contains('—')), "plain words, and no dashes for a pause");
    }

    #[test]
    fn the_guide_is_the_steps_then_the_references_then_the_catalog() {
        let stand_in = StandIn::new();
        let engine = stand_in.engine();
        assert!(guide(&engine).unwrap_err().starts_with("The film engine's comedy.md could not be read"));
        let folder = stand_in.dir().join("skills").join("video").join("references");
        std::fs::create_dir_all(&folder).unwrap();
        for (_, file, _) in REFERENCES {
            std::fs::write(folder.join(file), format!("what {file} says\n")).unwrap();
        }
        let text = guide(&engine).unwrap();
        assert!(text.starts_with(STEPS));
        let at: Vec<usize> = ["# How a film teaches", "# How a film is funny", "A joke that costs clarity goes", "what comedy.md says", "what storyboard.md says", "```json\nwhat example.storyboard.json says\n```", "## Characters"].iter().map(|words| text.find(words).expect(words)).collect();
        assert!(at.is_sorted(), "{text}");
    }
}
