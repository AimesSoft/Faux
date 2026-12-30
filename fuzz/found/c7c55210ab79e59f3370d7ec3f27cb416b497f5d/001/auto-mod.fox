module addon :sim
use sample.*
extend Mood{Busy else Mood.Awake}
patch inside on adjust at init raw{map(result){result+host.value}}