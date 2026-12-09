//! #360: a notebook's screen / tab / window with its sound as the program
//! source `-3` "Zdieľanie NB" (design #360 comment 7565485943). Here so far:
//! the sound — [`playout`] (the notebook's PCM as it arrived) and
//! [`audio_stage`] (one program block per boundary out of it).

pub mod audio_stage;
pub mod playout;
