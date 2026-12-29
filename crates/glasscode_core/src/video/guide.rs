//! The guide an agent follows to make a film: Glasscode's own steps and how a film teaches, then what
//! the engine says of comedy, of the storyboard's format and of everything a scene can hold. The steps
//! are ours because the engine's own skill speaks of its scripts, which a session here cannot run, and
//! the teaching because the engine has nothing on it: its films were funny and explained little. It speaks
//! to a manager who does not read code: hardly anyone reads a diff line by line any more, and what was
//! done, and why, still has to be understood.

use super::Engine;

/// The steps, in the words an agent reads.
pub const STEPS: &str = "\
# Make a film with Glasscode

Your film makes one thing clear to someone who does not know it yet. You write a storyboard, one JSON file. Glasscode draws it, reads it aloud and keeps the film. Run only the `glasscode video` commands below: they start the engine for you. `<storyboard>` is the path of your JSON file. It must lie in `.show-me-how/` of your worktree, in a folder of its own.

This guide is long, and some shells leave out the middle of a long answer. If yours says that it shortened this one, run `glasscode video guide` again with its output sent to a file in that folder, guide.md, and read the file in two or three parts, before you write anything: what a storyboard can hold is in the middle.

1. Read the brief. Then plan the lesson, before any storyboard, as \"How a film teaches\" below says. Write it to lesson.md in that folder: the one question the film answers, who watches, the one example, the plain story, the names it explains, what stands for what in the pictures, the gotcha (what goes wrong, or what most people get wrong) and the one sentence a viewer must repeat. When the film is about code, or about work that was done, add the list of all that matters, each with the file, line or commit that proves it and the words of the story that say it. A general subject needs no such list, only facts you are sure of. Nothing goes in the script that is not in the lesson.
2. Write the storyboard from the lesson, with `\"length\"` in seconds: the number your first message gives, or the one your lesson needs when that message leaves the length to you.
3. Run `glasscode video lint <storyboard>` until it is clean.
4. Run `glasscode video preview <storyboard>`, open the sheet it names, and fix what does not read. Each picture shows what the line says at that moment. Draw at most three full sheets; `--at 3.2,7` draws single moments.
5. Run `glasscode video render <storyboard>`, with the `--voice` your first message names, if it names one. It takes a few minutes and answers with the film's id. If your shell stops long commands, add `--detach`: the command then prints an id at once, and `glasscode wait <id>` says how far the film is until it is ready.
   - When it says that it waits for the person to look at the storyboard, do not wait with it: go on with step 6 and end your turn. Glasscode makes the film once they agree, and tells you when they want something changed.
   - When it answers `Not rendered, the person asks: …`, those are the person's own words. Change the storyboard as they ask, go through steps 3 and 4 again, then render it again.
6. End with the sentence the film teaches, what you left out and why, if anything, and the sources, one per line. For a general subject write \"general knowledge\", and any file you used.

## A film in chapters

One film runs 300 seconds at most. Split it only when your first message gives `\"length\": 300` or leaves the length to you, and the lesson needs more than that with nothing said twice. Chapters are for several questions that each stand alone, such as those of a session of many days. One pull request is mostly one question and one film: when its story is too long, first look for details that take more words than they weigh. One full film is better than two thin ones. Then:

- Plan the whole lesson first, and cut it where one question is answered and the next one comes up.
- Write two to four storyboards in the same folder, storyboard-1.json to storyboard-4.json, each at most 300 seconds long and with one sentence of its own to remember.
- Give each a title that says what this chapter shows, such as \"How the cache forgets\". No number and no \"part 2\": Glasscode says which chapter it is.
- The first chapter says what the whole story is about, and each later one takes up where the last one ended, in one line. The example, the characters and what stands for what stay the same.
- Take them through steps 3 to 5 one after the other, in order, and say which one it is when you render: `glasscode video render <storyboard> --chapter 2/3`. To change one later, render only that one, with the same `--chapter`. With the last one there, the film is whole.
";

/// How to plan the lesson, which step 1 asks for. The number of words is what films came out with: 504
/// words ran 221 seconds, 487 ran 235, 625 ran 299, and a short one full of acting 117 in 63. The
/// engine's `lint` guesses at one and a half for each second (`says_too_long`); its preview measures.
pub const TEACHING: &str = "\
# How a film teaches

You stand between the people who built a thing and the people who have to decide about it, and you speak both languages. After your film, someone who does not read code can explain the thing to others, with its real names. The lesson comes first, and it is one story. Plan it like this:

1. **The question.** The one question the film answers, in one line. Then who watches. Unless the request says otherwise, that is a manager: bright, busy and no programmer. They know what the product is for, and not how it is built. Take them seriously: they can follow anything that is explained, so leave nothing out for being technical, and never talk to them as to a child.
2. **One example.** Choose it first, because the whole film hangs on it: one person with a name who wants one thing, with real values, and numbers small enough to follow in the head. \"Some data\" is no example. \"Ada orders three lanterns, and her confirmation never comes\" is one. It is there in the first scene and in the last, and whatever the film explains, it explains when the example gets there. Say the real thing aloud in the first scene: what is ordered, the words of the search, a link as somebody would say it. Check that each wish makes sense to a viewer: would anybody really want that? Numbers you made up are called an example.
   - Of code or work, follow one real use of it through the system, from part to part, in the order in which things happen. That is how the viewer sees the architecture. Of a change, go that way twice: how it went before, and how it goes now.
   - To compare two things, do the same example both ways, side by side. Then say what came out differently, and when you would pick each.
3. **The story.** The whole lesson, as you would tell it to that manager over lunch. No scenes yet, and no jokes.
   - Start with the person of the example, what they want, and what is in the way.
   - Bring one new idea at a time. Each follows from the one before, and the script says the link aloud: \"so\", \"but then\", \"that is why\". Ideas that only an \"and\" could join are a list. Find what leads from one to the next. A \"so\" needs its cause before it, and a number needs what it tells us after it: when the cause was not said yet, say it first. One word means one thing in the whole film: two lists get two names.
   - Let the gotcha be the turn of the story: the simple idea goes wrong, or what most people believe turns out not to be so.
   - Say why it matters: what was at stake, or when you would use it.
4. **Every name, explained once.** Keep the real names of services, parts and methods: Postgres, a webhook, logistic regression. The viewer will hear them again in the next meeting. The first time the story gets to one, stop for two or three short sentences: the name, what it is in everyday words, what it does with the example, and why this one was taken. After that, use the name freely. Give a reason only when something you read gives it, or nobody could doubt it. Else say what the part is good for here, and invent nothing. One film carries six to eight such names. Of a part they will not hear of again, say what it does and leave the name out: \"a rule that says which programs may talk to each other\". Names that only the code needs, of files, functions and columns, stay out as well.
5. **One picture.** Find a thing from everyday life that works as the subject does, and that a cartoon character can do with its hands. What stands for something in the first scene stands for it in the last, and its label has the real name: the shelf is labelled \"Postgres\". Where the picture stops being true, say so if it matters.
6. **Nothing important is missing.** Of code or work, list in lesson.md all that was changed or decided and matters: what people will notice, how the parts work together now, each choice and its reason, what was given up, limits, risks, what somebody has to do, how far it is today (written, merged, or live?) and what is still open. Go through the brief for it from top to bottom, and through the changes themselves. Then write beside each the words of the story that say it. One that has none goes into the story. A smoother story or a better joke is no reason to drop one. But give each the words it weighs. What people notice, why it was done and what can go wrong is told in full. A limit, a number or a detail of how it runs gets half a sentence, and a few of them can share one. What you shortened must still be true, as things are set up today. Only what nobody would ever notice may stay out, such as renames, formatting and most tests.
7. **The end.** Go back to the person of the example: what is different for them now? Leave nothing hanging: each choice that came up is in the final advice, and each warning says what to do. Then say the whole thing back in two or three sentences. The last one is the sentence a viewer must repeat: `outro.say` says it, and `remember` has it in a few words.
8. **The test.** Read the story as that manager. Is there a name that nobody explained? Does a step, or a \"so\", need something that was not said yet? Does it only say that a thing is good, and not how it works? Can they now say what it was like before, what is different, why it was done and what it means for them? Is anything on the list not in it? Fix it, and read it again from the top.

This explains nothing: \"Orders are persisted in Postgres and indexed by customer.\" This is for children: \"The magic box remembers Ada's order!\" This is how you talk: \"Ada's order has to be kept somewhere, so it goes into Postgres. That is our database: picture one huge table that many programs can use at the same time. It has an index, like the one at the back of a book, so it finds Ada's row among a million others at once. We took Postgres because everything else we know about our customers is in there already.\"

Only now cut the story into scenes, one for each idea, or two when the example needs the room. The lines, read one after the other without the pictures, must still be that story. The picture shows what the line says at that moment, and a number of the example stands on a prop while the narrator speaks of it. After a new idea, a `pause` of about a second lets it sink in.

## How long it gets

The length follows from the story. A minute of film holds about 120 spoken words, because the acting and the pauses take time too. So count the words of your script: 360 words make a film of about three minutes, `\"length\": 180`. The preview says how long it really runs, and when that is too far from `length`.

- **Your first message leaves the length to you:** take what the story needs, and no more. Drop no idea and no step of the example to save time, and add nothing to fill it. A film about real work is seldom under two minutes: when yours is, look for what it only names and does not explain. One film holds at most 300 seconds, about 600 words. When nothing is said twice, each detail has only the words it weighs, and the story still has more, make chapters, as said above. Do not drop an idea to fit it into one film: a detail can go into half a sentence, an idea cannot.
- **It does, but the brief asks for a short film or a long one:** then the length is given after all, 60 for a short film and 300 for a long one, or the time that is asked for. A long film explains more, it does not say the same more slowly.
- **Your first message gives a length:** the story has to fit it. Teach fewer ideas and tell each one whole, instead of all of them in a hurry. What matters most to the viewer goes first. Say in your last message what had no room.
- **The lint or the preview says that the script is too long or too short for `\"length\"`:** if you chose the length, correct it, up to 300. Past that, cut what is said twice, or make chapters. If the length was given, change the script. That warning may tell you to aim for 90 to 100 words. That is for a film of one minute, and only for that.
";

/// The engine's own references, in the order they are read, and what is to be known before one.
const REFERENCES: [(&str, &str, &str); 3] = [
    ("How a film is funny", "comedy.md", "The lesson comes first. A joke that costs clarity goes, and no joke changes a fact. Short lines and lines of one word are for a punchline: what explains is said in whole sentences that join on to each other. The shape of four to seven scenes below is for a film of about a minute: a longer lesson has as many scenes as its ideas need."),
    ("The storyboard's format", "storyboard.md", ""),
    ("An example storyboard", "example.storyboard.json", "It shows the format, the acting and how props carry the numbers. Do not copy how it talks: it is a joke of one minute that explains one word, in lines that stand alone. Yours is a story whose sentences lead to each other, and it explains all it names."),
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
        let steps = ["plan the lesson, before any storyboard, as \"How a film teaches\" below says", "the one question", "who watches", "the one example", "the plain story", "the names it explains", "the gotcha", "the one sentence a viewer must repeat", "the list of all that matters", "the file, line or commit that proves it", "A general subject needs no such", "2. Write the storyboard from the lesson", "what you left out", "\"general knowledge\""];
        assert!(steps.iter().map(|words| find(STEPS, words)).is_sorted());
        let teaching = ["# How a film teaches", "**The question.**", "**One example.**", "the same example both ways, side by side", "**The story.**", "\"so\", \"but then\", \"that is why\"", "Let the gotcha be the turn", "**Every name, explained once.**", "**One picture.**", "**Nothing important is missing.**", "**The end.**", "**The test.**", "Only now cut the story into scenes", "## How long it gets", "Drop no idea"];
        assert!(teaching.iter().map(|words| find(TEACHING, words)).is_sorted());
        // As films came out: two words for each second. With the engine's one and a half, a script for
        // five minutes ran three and a half, and a story was cut that had room.
        assert!(TEACHING.contains("360 words make a film of about three minutes, `\"length\": 180`") && TEACHING.contains(&format!("{MOST} seconds, about {} words", MOST * 2)));
        assert!(![STEPS, TEACHING].iter().any(|text| text.contains('—')), "plain words, and no dashes for a pause");
    }

    /// Who watches, and what they are owed: the owner's words of 2026-12-29.
    #[test]
    fn a_film_explains_to_a_manager_and_leaves_nothing_out() {
        let numbered = |n: u32| {
            let from = TEACHING.find(&format!("\n{n}. **")).unwrap_or_else(|| panic!("point {n}"));
            let rest = &TEACHING[from + 1..];
            rest[..rest.find(&format!("\n{}. **", n + 1)).or_else(|| rest.find("\n\nOnly now")).unwrap()].to_string()
        };
        // Someone who does not read code, and is no child.
        assert!(numbered(1).contains("a manager") && numbered(1).contains("no programmer") && numbered(1).contains("never talk to them as to a child"));
        // One example joins the scenes, and of a change it goes both ways.
        assert!(numbered(2).contains("in the first scene and in the last") && numbered(2).contains("how it went before, and how it goes now"));
        // A service keeps its name, and gets the four things that make it clear.
        for owed in ["Keep the real names", "what it is in everyday words", "what it does with the example", "why this one was taken", "invent nothing"] {
            assert!(numbered(4).contains(owed), "{owed}");
        }
        assert!(!TEACHING.contains("or leave it out"), "a hard word is explained, not dropped");
        // Told in full, all of a large change took three chapters.
        assert!(numbered(4).contains("six to eight such names") && numbered(6).contains("the words it weighs") && STEPS.contains("One pull request is mostly one question and one film"));
        // What somebody who only listened still stumbled over.
        assert!(numbered(2).contains("Say the real thing aloud") && numbered(3).contains("One word means one thing"));
        assert!(numbered(6).contains("merged, or live") && numbered(6).contains("must still be true") && numbered(7).contains("Leave nothing hanging"));
        // What matters is listed first, and then found again in the story.
        assert!(numbered(6).contains("the words of the story that say it") && numbered(6).contains("no reason to drop one"));
    }

    /// Only a wish makes a film short: said in the first message, or in the request.
    #[test]
    fn a_short_film_is_one_that_was_asked_for() {
        let long = TEACHING.split("## How long it gets").nth(1).unwrap();
        for (words, length) in [("a short film", Length::Standard), ("a long one", Length::Walkthrough)] {
            assert!(long.contains(&format!("{} for {words}", length.seconds().unwrap())), "{words}");
        }
        assert!(long.contains("seldom under two minutes"));
    }

    /// The engine's example is a joke of one minute, and agents copied how it talks.
    #[test]
    fn the_engines_example_is_no_model_of_how_to_talk() {
        let before = |file: &str| REFERENCES.iter().find(|(_, name, _)| *name == file).unwrap().2;
        assert!(before("example.storyboard.json").contains("Do not copy how it talks"));
        assert!(before("comedy.md").contains("whole sentences"));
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
