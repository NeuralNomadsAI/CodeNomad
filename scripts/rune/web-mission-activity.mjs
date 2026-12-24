export function actorWindow(missionID,revision,order){
  return {
    context:{id:missionID,projectID:'fixture-project',revision,status:'active',
      coordinatorSessionId:'ses_existing',
      actors:[{sessionId:'ses_actor',title:'Acteur observé 🦀',location:{directory:'/fixture'},reportOwed:false,callOpen:false}],
      actorPage:{order,offset:0,end:1,total:1},
      discardedEvents:0,controlUnavailable:false,notificationUnavailable:false,cleanupUnavailable:false},
    coverage:'unknown',requests:{state:'unknown',items:[]},
    activity:{actors:[],family:{state:'unknown',members:[]}},
  }
}
