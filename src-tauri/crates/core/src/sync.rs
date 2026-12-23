//! Taking a lock that a panic elsewhere has poisoned.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The lock on `mutex`, also when a thread panicked while it held it.
///
/// `Mutex::lock` fails from then on ("poisoned"), and `lock().unwrap()` turns one panic into a
/// panic in every later caller: in a desktop app, one failed command would take every command
/// after it down too. This takes the guard regardless.
///
/// That is right only for state that is whole at every moment at which code holding the lock can
/// panic: a value that is replaced in one assignment, a map an entry is put into or taken out
/// of, a connection that is opened again when it is found broken. Do not use it for state that
/// is changed in several steps with a point of failure between them; such state needs the
/// poison, or a repair of its own.
pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::lock;
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_poisoned_mutex_still_gives_its_value() {
        let shared = Arc::new(Mutex::new(1));
        let held = shared.clone();
        let panicked = std::thread::spawn(move || {
            let mut guard = held.lock().unwrap();
            *guard = 2;
            panic!("while the lock is held");
        })
        .join();
        assert!(panicked.is_err());
        assert!(shared.is_poisoned());
        assert_eq!(*lock(&shared), 2);
        *lock(&shared) = 3;
        assert_eq!(*lock(&shared), 3);
    }
}
