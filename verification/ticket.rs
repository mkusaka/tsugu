// Abstract model of frontends/macos/src/ticket.rs. Loom checks the atomic implementation.
use vstd::prelude::*;
verus! {
#[derive(PartialEq,Eq)]
enum State { Queued, Ready, Closed }
enum Event { Publish, Consume, Cancel }

spec fn step(s:State, e:Event) -> State {
 match e {
   Event::Cancel => State::Closed,
   Event::Publish => if s == State::Queued {State::Ready} else {s},
   Event::Consume => if s == State::Ready {State::Closed} else {s},
 }
}
spec fn accepted(s:State,e:Event)->bool { s==State::Ready && e is Consume }

proof fn terminal(e:Event)
 ensures step(State::Closed,e)==State::Closed, !accepted(State::Closed,e) {}
proof fn cancel_wins(s:State,e:Event)
 ensures !accepted(step(s,Event::Cancel),e),
         step(step(s,Event::Cancel),e)==State::Closed {}
proof fn single_use(s:State, a:Event, b:Event)
 requires accepted(s,a)
 ensures !accepted(step(s,a),b),step(s,a)==State::Closed {}
proof fn no_unpublished_commit(e:Event)
 ensures !accepted(State::Queued,e) {}
}
fn main(){}
